#![cfg(feature = "builder")]
//! Pass 12 `ibex` CLI & AOT linker regression tests (Bugs C8, C10, C12, C13, C14).
use std::path::PathBuf;
use std::process::Command;
struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        // Parallel fixtures can start within the same clock tick.
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "ibex_p12_cli_{tag}_{}_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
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
mod compat;
fn ibex_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ibex"))
}
#[test]
fn c8_c12_c13_c14_cli_error_codes_and_guards() {
    let td = TempDir::new("guards");

    // C8: keep the -p result live through evaluation and printing under GC stress.
    let out = crate::compat::trusted(Command::new(ibex_bin()))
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

    // @ref LLP 0019.003#6-source-loader — missing mains throw in the live loader.
    let missing = td.path().join("does_not_exist.ts");
    let out = crate::compat::trusted(Command::new(ibex_bin())).arg(&missing).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("MODULE_NOT_FOUND"));
    let out = crate::compat::trusted(Command::new(ibex_bin())).args(["--bundler", "bun"]).arg(&missing).output().unwrap();
    assert_eq!(out.status.code(), Some(2));

    // C14: corrupt IBC file exits with code 2 (EXIT_USAGE_OR_IO).
    let bad_ibc = td.path().join("corrupt.ibc");
    let mut bad_bytes = ibex_bc::format::IBC_MAGIC.to_vec();
    bad_bytes.extend_from_slice(b"\x02\x00\x00\x00truncated");
    std::fs::write(&bad_ibc, &bad_bytes).unwrap();
    let out_bad_ibc = crate::compat::trusted(Command::new(ibex_bin()))
        .arg(&bad_ibc)
        .output()
        .expect("run corrupt ibc");
    assert_eq!(out_bad_ibc.status.code(), Some(2));

    // C12: `ibex build` rejects default output colliding with an existing directory.
    let sub = td
        .path()
        .join(format!("app{}", std::env::consts::EXE_SUFFIX));
    std::fs::create_dir_all(&sub).unwrap();
    let entry = td.path().join("app.ts");
    std::fs::write(&entry, "console.log('hi');\n").unwrap();
    let out_dir = crate::compat::trusted(Command::new(ibex_bin()))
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
    let out_cross = crate::compat::trusted(Command::new(ibex_bin()))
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

#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "pass12_cli/windows_archive.rs"]
mod windows_archive;
// @ref LLP 0019.003#3-built-in-identity-and-discovery — run the public entry in a real CLI host.
fn node_fixture_output(dir: &TempDir, entry: &str, args: &[&str]) -> std::process::Output {
    let output = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", "--bundler", "native"])
        .arg(dir.path().join(entry))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    output
}

fn run_node_fixture(dir: &TempDir, entry: &str, args: &[&str]) -> String {
    let output = node_fixture_output(dir, entry, args);
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn node_async_context_survives_interleaved_io_and_collection() {
    let dir = TempDir::new("async_context");
    let entry = dir.path().join("context.cjs");
    let exe = dir.path().join("context");
    std::fs::write(&entry, include_str!("fixtures/context.cjs")).unwrap();
    let build = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["build", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
        .arg(&entry)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let mut source = crate::compat::trusted(Command::new(ibex_bin()));
    source.arg(&entry);
    for mut command in [source, Command::new(&exe)] {
        let out = command
            .current_dir(dir.path())
            .env("IBEX_GC_STRESS", "1")
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, b"ok\n");
    }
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
    for package in ["sqlite", "inspector"] {
        std::fs::create_dir_all(dir.path().join("node_modules").join(package)).unwrap();
    }
    write(
        "node_modules/sqlite/index.js",
        "module.exports = 'package';",
    );
    write("node_modules/inspector/promises.js", "module.exports = 'shadow';");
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
    assert_eq!(run_node_fixture(&dir, "cli.js", &["--run"]), "root/package\n");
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
        ("require('inspector/promises')", "node:inspector/promises"),
        ("require('vm')", "node:vm"),
        ("require('repl')", "node:repl"),
        ("import { start } from 'node:repl'; start()", "node:repl"),
        ("import { Script } from 'node:vm'; console.log(Script)", "node:vm"),
        ("require('node:bogus')", "node:bogus"),
        ("require(process.argv[2])", "dynamic require"),
    ] {
        write("entry.js", source);
        let out = crate::compat::trusted(Command::new(ibex_bin()))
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
const enabled = ["crypto", "zlib", "node:sqlite", "sqlite", "http", "net", "https", "tls", "worker_threads"];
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
            "{},{},{},false,{},{},{},{},true\n",
            cfg!(feature = "crypto"),
            cfg!(feature = "zlib"),
            cfg!(feature = "sqlite"),
            cfg!(feature = "net"),
            cfg!(feature = "net"),
            cfg!(feature = "net"),
            cfg!(feature = "net")
        )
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
fn node_http_and_tcp_require_an_enabled_network_host() {
    let dir = TempDir::new("node_network");
    let file = dir.path().join("server.cjs");
    for name in ["http", "https", "net", "tls"] {
        std::fs::write(
            &file,
            format!("const api = require('{name}'); console.log(typeof api);"),
        )
        .unwrap();
        let mut cmd = crate::compat::trusted(Command::new(ibex_bin()));
        cmd.arg("run");
        if cfg!(feature = "net") {
            cmd.arg("--no-web");
        }
        let out = cmd.arg(&file).output().unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(&format!("node:{name}")),
            "{out:?}"
        );
    }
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
    let out = crate::compat::trusted(Command::new(ibex_bin()))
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
    let output = crate::compat::trusted(Command::new(ibex_bin())).arg(&file).output().unwrap();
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
import {AsyncLocalStorage} from "node:async_hooks";
const storage = new AsyncLocalStorage();
storage.enterWith("snapshot");
let installed;
process.nextTick(() => { installed = ["crypto", "http", "node:sqlite"].map(isBuiltin); });
export function main() {
  const saved = storage.getStore();
  storage.run("live", async () => {
    await 1;
    console.log(installed.join(","), saved, storage.getStore());
  });
}"#,
    )
    .unwrap();
    for (profile, expected) in [
        ("cli", "false,false,false snapshot live\n"),
        ("sqlite", "true,true,true snapshot live\n"),
    ] {
        let exe = dir.path().join(profile);
        let build = crate::compat::trusted(Command::new(ibex_bin()))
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
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .arg("app.mjs")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"true 42 31\n");
}

// @ref LLP 0019.003#6-source-loader — Node v26.7.0 observed results, including
// cleanup of both the failed leaf and its otherwise-valid parent.
#[test]
fn node_source_optional_requires_are_catchable_and_failures_retry() {
    let dir = TempDir::new("optional");
    let write = |name: &str, data: &str| std::fs::write(dir.path().join(name), data).unwrap();
    write("outer.cjs", "module.exports = require('./inner.cjs');");
    write(
        "inner.cjs",
        r#"if (!globalThis.retried) {
  globalThis.retried = true;
  require('missing-optional-package');
}
module.exports = { parent: module.parent, during: module.loaded };"#,
    );
    write(
        "main.cjs",
        r#"const {Module} = require('node:module');
const path = require('path');
function never() { require('./unreachable.cjs'); }
console.log(this === exports, module instanceof Module, require.main === module,
  module.loaded, module.parent, Module._cache === require.cache);
try { require('./outer.cjs'); }
catch (e) {
  console.log(e.code, e.requireStack.map(p => path.basename(p)).join(','),
    module.children.length, Object.keys(require.cache).length);
}
const value = require('./outer.cjs');
console.log(value.parent === module.children[0], value.during, value.parent.loaded,
  value.parent.children[0].loaded, require('./outer.cjs') === value, module.children.length);
process.nextTick(() => console.log(module.loaded));"#,
    );
    assert_eq!(
        run_node_fixture(&dir, "main.cjs", &[]),
        "true true true false null true\nMODULE_NOT_FOUND inner.cjs,outer.cjs,main.cjs 0 1\ntrue false true true true 1\ntrue\n"
    );

    // Only trusted source require can retry a missing file. Keep static links closed.
    write("missing.cjs", "try { require('./absent.cjs'); } catch {}");
    write("missing.mjs", "import './absent.cjs';");
    for (command, file) in [("build", "missing.cjs"), ("run", "missing.mjs")] {
        let output = crate::compat::trusted(Command::new(ibex_bin()))
            .args([command, "--bundler", "native"])
            .arg(dir.path().join(file))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(7), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("absent.cjs"));
    }
}

#[test]
fn node_packaged_optional_dependencies_are_fixed_at_build_time() {
    let dir = TempDir::new("optional_bundle");
    let entry = dir.path().join("main.cjs");
    let exe = dir.path().join("optional");
    let modules = dir.path().join("node_modules");
    std::fs::create_dir_all(modules.join("installed")).unwrap();
    std::fs::write(
        modules.join("installed/index.js"),
        "module.exports = 'bundled';",
    )
    .unwrap();
    std::fs::write(
        &entry,
        r#"try { console.log(require("installed")); } catch { console.log("wrong branch"); }
function optional() {
  try { return require("@ibex-test/absent").value; }
  catch (err) { return err.code; }
}
console.log(optional(), optional());
try { require("missing-optional-package"); } catch (e) {
  console.log(e.message.includes("Cannot find module 'missing-optional-package'"));
}"#,
    )
    .unwrap();
    let build = crate::compat::trusted(Command::new(ibex_bin()))
        .args([
            "build",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
        ])
        .arg(&entry)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    std::fs::remove_dir_all(modules.join("installed")).unwrap();
    std::fs::create_dir_all(modules.join("@ibex-test/absent")).unwrap();
    std::fs::write(
        modules.join("@ibex-test/absent/index.js"),
        "exports.value = 'installed too late';",
    )
    .unwrap();
    let output = Command::new(exe).current_dir(dir.path()).output().unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert_eq!(
        output.stdout,
        b"bundled\nMODULE_NOT_FOUND MODULE_NOT_FOUND\ntrue\n"
    );
}

#[test]
fn node_optional_package_handling_preserves_closed_graph_errors() {
    let dir = TempDir::new("required_bundle");
    let entry = dir.path().join("main.cjs");
    let pkg = dir.path().join("node_modules/broken-dep");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("index.js"), "require('ibex-test-missing')").unwrap();
    for source in [
        "require('ibex-test-missing')",
        "try { require('broken-dep') } catch {}",
        "try { require('ibex-test-missing') } finally {}",
        "try {} catch { require('ibex-test-missing') }",
        "try {} catch {} finally { require('ibex-test-missing') }",
        "try { const later = () => require('ibex-test-missing') } catch {}",
        "try { require('ibex-test-missing/subpath') } catch {}",
        "try { require('node:ibex-unknown') } catch {}",
        "try { require(process.argv[2]) } catch {}",
    ] {
        std::fs::write(&entry, source).unwrap();
        let out = crate::compat::trusted(Command::new(ibex_bin()))
            .args(["build", "--no-emit", "--bundler", "native"])
            .arg(&entry)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(7), "{source} {out:?}");
    }
}

#[test]
fn node_source_cache_invalidation_and_json_identity_across_graphs() {
    let dir = TempDir::new("reload");
    let write = |name: &str, data: &str| std::fs::write(dir.path().join(name), data).unwrap();
    write("config.json", r#"{"count":1}"#);
    write("plugin.cjs", "module.exports = require('./config.json');");
    write(
        "state.cjs",
        "module.exports = { n: 1, get lazy() { throw Error('unused getter'); } };",
    );
    write(
        "entry.mjs",
        r#"import config from './config.json' with { type: 'json' };
import {createRequire} from 'node:module';
const req = createRequire(import.meta.url);
const run = req('./run.cjs');
console.log(req.main === undefined, req('./config.json') === config, run === config);
config.count++;
console.log(req(process.argv[2]).count, req('./run.cjs') === run);"#,
    );
    write(
        "run.cjs",
        r#"const fs = require('node:fs');
const other = require('module').createRequire(__filename);
const filename = require.resolve('./state.cjs');
const state = other('./state.cjs');
console.log(require('./state.cjs') === state, state.n, require.cache[filename].loaded);
require.cache[filename] = { exports: 42 };
console.log(require('./state.cjs'), other('./state.cjs'));
delete require.cache[filename];
fs.writeFileSync(filename, 'module.exports=43;');
console.log(require('./state.cjs'));
module.exports = require('./config.json');"#,
    );
    assert_eq!(
        run_node_fixture(&dir, "entry.mjs", &["./plugin.cjs"]),
        "true 1 true\n42 42\n43\ntrue true true\n2 true\n"
    );
}

// @ref LLP 0019.003#6-source-loader — literal and computed imports share one ESM evaluation.
#[test]
fn node_source_imports_reuse_namespaces_and_wait_for_tla() {
    let dir = TempDir::new("dynamic_import");
    let write = |name: &str, data: &str| std::fs::write(dir.path().join(name), data).unwrap();
    write(
        "shared.mjs",
        r#"globalThis.evals = (globalThis.evals || 0) + 1;
export const instance = { calls: 0 };"#,
    );
    write(
        "plugin.mjs",
        r#"import { instance } from "./shared.mjs";
export const info = import.meta;
await Promise.resolve();
instance.calls++;
export { instance };"#,
    );
    write("config.json", r#"{"value":42}"#);
    write("cjs.cjs", "exports.config = require('./config.json');");
    write(
        "main.mjs",
        r#"import {instance} from "./shared.mjs";
import * as fs from "node:fs";
const plugin = process.argv[2];
const [a,b] = await Promise.all([import(plugin),import(plugin)]);
console.log(import.meta.main, a.info.main, a.info.filename === a.info.dirname + "/plugin.mjs",
  import.meta.resolve(plugin) === a.info.url, a.info.resolve("fs"), Object.getPrototypeOf(a.info));
const shared = await import("./shared." + "mjs");
const cjs = await import("./cjs." + "cjs");
const builtin = "fs";
console.log(a === b, a.instance === instance, shared.instance === instance,
  instance.calls, globalThis.evals, fs === await import(builtin));
const json = await import("./config." + "json",{with:{type:"json"}});
console.log(json.default === cjs.default.config);
for (const file of ["./missing.cjs", "./config.json"]) {
  try { await import(file); } catch(e) { console.log(e.code); }
}
try { await import("./never-installed.mjs"); } catch(e) { console.log(e.code); }"#,
    );
    assert_eq!(
        run_node_fixture(&dir, "main.mjs", &["./plugin.mjs"]),
        "true false true true node:fs null\ntrue true true 1 1 true\ntrue\nERR_MODULE_NOT_FOUND\nERR_IMPORT_ATTRIBUTE_MISSING\nERR_MODULE_NOT_FOUND\n"
    );
    write("lazy.mjs", "console.log('imported'); export default 4;");
    write(
        "caller.cjs",
        r#"const p = import("./lazy.mjs");
process.nextTick(() => console.log("tick"));
Promise.resolve().then(() => console.log("promise"));
console.log("after");
Promise.all([p, import("./lazy.mjs")]).then(([a,b]) => console.log(a === b, a.default));"#,
    );
    assert_eq!(
        run_node_fixture(&dir, "caller.cjs", &[]),
        "after\ntick\npromise\nimported\ntrue 4\n"
    );
}

#[cfg(unix)]
#[test]
fn node_constants_drive_real_fs_operations() {
    let dir = TempDir::new("fs_constants");
    std::fs::write(
        dir.path().join("flags.mjs"),
        r#"import c, {O_CREAT, O_EXCL, O_RDWR, R_OK, W_OK, S_IFREG, X_OK} from "node:constants";
import fs from "node:fs";
import {constants, open} from "fs/promises";
import os from "os";
const filename = process.argv[2];
console.log(c === process.getBuiltinModule("constants"), fs.constants === constants,
  c.ENOENT === os.constants.errno.ENOENT, c.SIGINT === os.constants.signals.SIGINT,
  Object.getOwnPropertyDescriptor(constants, "O_CREAT").writable);
const flags = O_CREAT | O_EXCL | O_RDWR;
const fd = fs.openSync(filename, flags, "600");
fs.writeSync(fd, "hi");
const st = fs.fstatSync(fd);
console.log(st.mode & 0o777, (st.mode & c.S_IFMT) === S_IFREG, st.size);
fs.closeSync(fd);
fs.accessSync(filename, R_OK | W_OK);
for (const check of [() => fs.accessSync(filename, X_OK),
  () => fs.openSync(filename, flags), () => fs.openSync(filename, "not-a-flag")]) {
  try { check(); } catch (e) { console.log(e.code); }
}
const h = await open(filename, constants.O_WRONLY | constants.O_APPEND);
await h.write("!");
await h.close();
console.log(fs.readFileSync(filename, "utf8"));"#,
    )
    .unwrap();
    let tmp = dir.path().join("data");
    assert_eq!(
        run_node_fixture(&dir, "flags.mjs", &[tmp.to_str().unwrap()]),
        "true true true true false\n384 true 2\nEACCES\nEEXIST\nERR_INVALID_ARG_VALUE\nhi!\n"
    );
}

#[test]
fn node_format_with_options_preserves_values_and_avoids_getters() {
    let dir = TempDir::new("format");
    std::fs::write(
        dir.path().join("format.mjs"),
        r#"import { format, inspect, formatWithOptions } from 'node:util';
console.log(formatWithOptions({depth:0}, '%O', { x: { value: 1 } }));
console.log(formatWithOptions({}, '%d %i %s %% %j', -0, '42.5', 7n, 'ok'));
console.log(format('a', [1, 2], false, undefined), inspect('hi'));
console.log(inspect({ get trap() { throw Error("unused"); } }));
const cyclic = {};
cyclic.self = cyclic;
console.log(format('%j', cyclic));
try { formatWithOptions(null, 'a'); } catch (e) { console.log(e.code); }"#,
    )
    .unwrap();
    assert_eq!(
        run_node_fixture(&dir, "format.mjs", &[]),
        "{ x: [Object] }\n-0 42 7n % \"ok\"\na [ 1, 2 ] false undefined 'hi'\n{ trap: [Getter] }\n[Circular]\nERR_INVALID_ARG_TYPE\n"
    );
}

#[test]
fn node_require_cache_only_shadows_bare_builtins_and_error_matchers_check_properties() {
    let dir = TempDir::new("shadow");
    std::fs::write(
        dir.path().join("test.cjs"),
        r#"const assert = require("node:assert/strict");
const native = require("fs");
const other = require("node:module").createRequire(__filename);
require.cache.fs = {exports:42};
require.cache["node:fs"] = {exports:0};
console.log(require("fs"), other("fs"), native === require("node:fs"), native === other("node:fs"));
delete require.cache.fs;
console.log(require("fs") === native);
const fail = () => { throw Object.assign(new TypeError("boom"), {code:"MY_ERROR"}); };
assert.throws(fail, {name:"TypeError", message:/boom/, code:"MY_ERROR"});
assert.throws(fail, TypeError);
for (const expected of [{code:"OTHER"}, /wrong/, RangeError, () => false]) {
  try { assert.throws(fail, expected); }
  catch (error) { console.log(error instanceof assert.AssertionError, error.code, error.operator); }
}
assert.rejects(Promise.reject(new Error("boom")), /boom/).then(() => console.log("checked"));"#,
    )
    .unwrap();
    let expected = "true ERR_ASSERTION throws\n".repeat(4);
    assert_eq!(
        run_node_fixture(&dir, "test.cjs", &[]),
        format!("42 42 true true\ntrue\n{expected}checked\n")
    );
}

#[test]
fn bundled_builtin_exports_and_user_vars_are_module_local() {
    let dir = TempDir::new("local_bindings");
    let entry = dir.path().join("entry.mjs");
    std::fs::write(
        &entry,
        r#"import { formatWithOptions, TextEncoder } from "node:util";
import { URL } from "node:url";
var privateName = "module";
console.log(formatWithOptions({}, "%s %d", privateName, 42),
  TextEncoder === globalThis.TextEncoder, URL === globalThis.URL,
  Object.hasOwn(globalThis, "privateName"));"#,
    )
    .unwrap();
    for bundler in ["native", "bun"] {
        if bundler == "bun" && Command::new("bun").arg("--version").output().is_err() {
            continue;
        }
        let out = crate::compat::trusted(Command::new(ibex_bin()))
            .args(["run", "--bundler", bundler])
            .arg(&entry)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{bundler}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.stdout, b"module 42 true true false\n", "{bundler}");
    }
}

#[test]
fn node_main_thread_environment_buffer_and_global_descriptors() {
    let dir = TempDir::new("main_thread");
    std::fs::write(
        dir.path().join("main.mjs"),
        r#"import {isMainThread, isInternalThread, setEnvironmentData, getEnvironmentData, threadId, threadName, parentPort, workerData} from 'node:worker_threads';
import { atob, btoa } from 'node:buffer';
import { config, features } from 'node:process';
import assert from 'node:assert/strict';
const workers = process.getBuiltinModule("worker_threads");
const proc = process;
for (const [name, original] of [["process", proc], ["Buffer", Buffer]]) {
  const desc = Object.getOwnPropertyDescriptor(globalThis, name);
  assert.ok(desc.configurable && !desc.enumerable);
  assert.equal(typeof desc.get, "function");
  assert.equal(typeof desc.set, "function");
  globalThis[name] = "mock";
  assert.equal(name === "process" ? process : Buffer, "mock");
  assert.equal(name === "process" ? proc.getBuiltinModule("process") : proc.getBuiltinModule("buffer").Buffer, original);
  globalThis[name] = original;
  assert.equal(desc.get(), original);
}
const value = {number:1};
setEnvironmentData("key",value);
console.log(isMainThread, isInternalThread, threadId, threadName === "", parentPort, workerData);
console.log(workers.getEnvironmentData("key") === value, workers.SHARE_ENV === Symbol.for("nodejs.worker_threads.SHARE_ENV"));
workers.setEnvironmentData("key",undefined);
console.log(getEnvironmentData("key"), Object.isFrozen(config), Object.isFrozen(config.variables), typeof features.ipv6);
console.log(globalThis.atob === atob, globalThis.btoa === btoa, atob(btoa("check")));
console.log(Object.keys(globalThis).filter(k=>k.startsWith("__ibex_") || ["process","Buffer","console","URL","TextEncoder"].includes(k)).length);"#,
    )
    .unwrap();
    assert_eq!(
        run_node_fixture(&dir, "main.mjs", &[]),
        "true false 0 true null null\ntrue true\nundefined true true boolean\ntrue true check\n0\n"
    );
    let file = dir.path().join("worker.mjs");
    std::fs::write(
        &file,
        "import { Worker } from 'node:worker_threads'; console.log(typeof Worker);",
    )
    .unwrap();
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", "--bundler", "native"])
        .arg(file)
        .output()
        .unwrap();
    if cfg!(feature = "workers") {
        assert!(out.status.success() && out.stdout == b"function\n", "{out:?}");
        return;
    }
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("worker_threads") && err.contains("Worker"),
        "{err}"
    );
}

#[cfg(feature = "net")]
#[test]
fn node_ip_literals_scopes_and_network_defaults() {
    let dir = TempDir::new("net_ip");
    std::fs::write(
        dir.path().join("entry.mjs"),
        r#"import net, { isIP, isIPv4, isIPv6, setDefaultAutoSelectFamily, getDefaultAutoSelectFamilyAttemptTimeout } from "node:net";
const n = process.getBuiltinModule("net");
console.log(net === n, isIPv4("192.0.2.1"), isIPv6("fe80::1%eth0.0"),
  isIP("127.00.0.1"), isIP("::1%"), isIP("::ffff:192.0.2.1"), isIP({toString:()=>"127.0.0.1"}));
console.log(n.getDefaultAutoSelectFamily(), getDefaultAutoSelectFamilyAttemptTimeout());
setDefaultAutoSelectFamily(false);
n.setDefaultAutoSelectFamilyAttemptTimeout(1);
console.log(net.getDefaultAutoSelectFamily(), getDefaultAutoSelectFamilyAttemptTimeout());
for(const fn of [()=>setDefaultAutoSelectFamily(1),...["5", 0, 1.5, 2147483648].map(x=>()=>n.setDefaultAutoSelectFamilyAttemptTimeout(x))]) {
  try { fn(); } catch(e) { console.log(e.code); }
}"#,
    )
    .unwrap();
    assert_eq!(
        run_node_fixture(&dir, "entry.mjs", &[]),
        concat!(
            "true true true 0 0 6 4\ntrue 500\nfalse 10\n",
            "ERR_INVALID_ARG_TYPE\nERR_INVALID_ARG_TYPE\n",
            "ERR_OUT_OF_RANGE\nERR_OUT_OF_RANGE\nERR_OUT_OF_RANGE\n"
        )
    );
}

#[cfg(unix)]
#[test]
fn node_umask_roundtrips_and_changes_file_permissions_in_the_child() {
    let dir = TempDir::new("umask");
    std::fs::write(
        dir.path().join("mode.cjs"),
        r#"const fs = require("node:fs");
const before = process.umask();
try {
  console.log(process.umask("0077") === before, process.umask(), process.umask());
  const file = process.argv[2];
  const fd = fs.openSync(file, "wx", 0o666);
  fs.closeSync(fd);
  console.log((fs.statSync(file).mode & 0o777).toString(8));
  for(const bad of [null, "", "078", -1, 1.2, 2**32]) {
    try { process.umask(bad); } catch(e) { console.log(e.code); }
  }
} finally {
  console.log(process.umask(before), process.umask() === before);
}"#,
    )
    .unwrap();
    assert_eq!(
        run_node_fixture(
            &dir,
            "mode.cjs",
            &[dir.path().join("file").to_str().unwrap()]
        ),
        concat!(
            "true 63 63\n600\nERR_INVALID_ARG_TYPE\nERR_INVALID_ARG_VALUE\nERR_INVALID_ARG_VALUE\n",
            "ERR_OUT_OF_RANGE\nERR_OUT_OF_RANGE\nERR_OUT_OF_RANGE\n63 true\n"
        )
    );
}

#[test]
fn node_exit_listener_exceptions_fail_the_process() {
    let dir = TempDir::new("exit_listeners");
    let file = dir.path().join("exit.cjs");
    for event in ["beforeExit", "exit"] {
        std::fs::write(&file, format!(
            "process.on('{event}', () => {{ require('node:assert').fail('listener failure'); }});"
        )).unwrap();
        let out = crate::compat::trusted(Command::new(ibex_bin())).arg(&file).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{event}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("listener failure"), "{event}: {err}");
    }
    std::fs::write(
        &file,
        r#"process.on("beforeExit", () => console.log("unexpected"));
process.on("exit", code => { console.log("exiting", code); process.exitCode = 6; });
process.exit(4);"#,
    )
    .unwrap();
    let out = crate::compat::trusted(Command::new(ibex_bin())).arg(&file).output().unwrap();
    assert_eq!(out.status.code(), Some(6));
    assert_eq!(out.stdout, b"exiting 4\n");
}

#[test]
fn node_sys_warns_only_when_loaded_and_reuses_util() {
    let dir = TempDir::new("legacy_sys");
    let entry = dir.path().join("sys.cjs");
    std::fs::write(
        &entry,
        r#"const mod = require("module");
console.log(mod.builtinModules.includes("sys"), mod.isBuiltin("sys"));
if (process.argv[2]) {
  const util = require("util");
  console.log(require("sys") === util, process.getBuiltinModule("node:sys") === util);
}"#,
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "sys.cjs", &[]), "true true\n");
    let out = node_fixture_output(&dir, "sys.cjs", &["load"]);
    assert_eq!(out.stdout, b"true true\ntrue true\n");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(err.matches("DEP0025").count(), 1, "{err}");
}

#[test]
fn node_util_call_sites_use_the_callers_source_locations() {
    let dir = TempDir::new("call_sites");
    std::fs::write(
        dir.path().join("trace.mjs"),
        r#"import {getCallSites} from 'node:util';
function inner() {
  const sites = getCallSites(2);
  console.log(sites.length, Object.getPrototypeOf(sites[0]) === null, typeof sites[0].scriptId);
  for (const s of sites) console.log(s.functionName, s.scriptName.endsWith('trace.mjs'),
    s.lineNumber, s.columnNumber > 0 && s.column === s.columnNumber);
}
function outer() { inner(); }
outer();
for (const n of [0, 201, 1.5, '1', null, {sourceMap:42}]) {
  try { getCallSites(n); } catch (err) { console.log(err.code); }
}"#,
    )
    .unwrap();
    assert_eq!(
        run_node_fixture(&dir, "trace.mjs", &[]),
        concat!(
            "2 true string\ninner true 3 true\nouter true 8 true\n",
            "ERR_OUT_OF_RANGE\nERR_OUT_OF_RANGE\nERR_OUT_OF_RANGE\n",
            "ERR_INVALID_ARG_TYPE\nERR_INVALID_ARG_TYPE\nERR_INVALID_ARG_TYPE\n"
        )
    );
}

#[test]
fn node_http_dependencies_handle_urls_unicode_and_delayed_stream_consumption() {
    let dir = TempDir::new("http_deps");
    std::fs::write(
        dir.path().join("deps.cjs"),
        r#"const assert = require("assert");
const url = require("url");
const punycode = require("punycode");
const {Writable, PassThrough} = require("stream");
const name = 'mañana.🌱';
assert.equal(2, '2');
assert.notEqual(1, '2');
assert.throws(() => assert.strict.equal(2, '2'), assert.AssertionError);
console.log(punycode.toASCII(name), punycode.toUnicode(punycode.toASCII(name)));
const address = url.parse("http://u:p@localhost:123/abc?test=42");
console.log(address.hostname, address.port, address.auth, address.path,
  url.resolve(url.format(address), "../other"));
function Wrapper() { Writable.call(this); }
Wrapper.prototype = Object.create(Writable.prototype);
const w = new Wrapper();
w.once("ready", () => console.log("ready"));
w.emit("ready");
const stream = new PassThrough();
stream.end("body");
Promise.resolve().then(async () => {
  let result = "";
  for await (const chunk of stream) result += chunk;
  console.log(result);
});"#,
    )
    .unwrap();
    let output = node_fixture_output(&dir, "deps.cjs", &[]);
    let warnings = String::from_utf8(output.stderr).unwrap();
    assert!(warnings.starts_with("(node:"));
    assert!(warnings.contains(") [DEP0169] DeprecationWarning: `url.parse()`"));
    assert_eq!(warnings.matches("DEP0169").count(), 1);
    assert!(warnings.contains("--trace-deprecation"));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "xn--maana-pta.xn--uh8h mañana.🌱\nlocalhost 123 u:p /abc?test=42 http://u:p@localhost:123/other\nready\nbody\n"
    );
}

// @ref LLP 0019.003#41-file-io — the same callbacks, handles and streams run in both hosts.
#[test]
fn node_file_operations_streams_and_embedded_descriptors() {
    let dir = TempDir::new("file_operations");
    let entry = dir.path().join("files.cjs");
    let asset = dir.path().join("asset.txt");
    let exe = dir.path().join("files");
    std::fs::write(&asset, "asset").unwrap();
    std::fs::write(
        &entry,
        r#"'use strict';
const fs = require("node:fs"), fsp = require("node:fs/promises");
const {pipeline} = require("node:stream/promises");
const {Readable, Writable} = require("node:stream");
const {promisify} = require("node:util");
const assert = require("node:assert/strict");
async function main() {
  const turns = [];
  const ready = new Promise((resolve,reject) => {
    fs.writeFile("data", "abcdef", {flag:"wx"}, function(err) {
      if (err) return reject(err);
      assert.equal(this, undefined);
      turns.push("write");
      resolve();
    });
  });
  Promise.resolve().then(() => turns.push("promise"));
  process.nextTick(() => turns.push("tick"));
  await ready;
  assert.equal(turns.join(), "tick,promise,write");
  await assert.rejects(fsp.writeFile("data", "bad", {flag:"wx"}), {code:"EEXIST"});
  await assert.rejects(fsp.readFile("missing"), {code:"ENOENT",syscall:"open",path:"missing"});
  const ctrl = new AbortController();
  ctrl.abort();
  await assert.rejects(fsp.readFile("data",{signal:ctrl.signal}), {code:"ABORT_ERR"});
  const st = await promisify(fs.stat)("data");
  assert(st instanceof fs.Stats && st.isFile() && st.size === 6);
  const fh = await fsp.open("data","r+");
  const buf = Buffer.alloc(3, 45);
  assert.equal((await fh.read(buf,1,1,3)).bytesRead, 1);
  assert.equal(buf.toString(), "-d-");
  assert.equal((await fh.write("X",4)).bytesWritten, 1);
  assert.equal((await fh.read(buf)).bytesRead, 3);
  assert.equal(buf.toString(), "abc");
  const pending = fh.readFile("utf8");
  const closing = fh.close();
  assert.equal(await pending, "dXf");
  await closing;
  assert.equal(fh.fd,-1);
  await assert.rejects(fh.stat(), {code:"EBADF"});
  const fd = fs.openSync("data","r");
  const res = await promisify(fs.read)(fd,buf,0,2,2);
  assert.equal(res.bytesRead,2);
  assert.equal(res.buffer,buf);
  assert.equal(fs.readFileSync(fd,"utf8"),"abcdXf");
  fs.closeSync(fd);
  await fsp.mkdir("sub");
  await fsp.link("data","sub/alias");
  await fsp.copyFile("data","sub/alias");
  const dir = await fsp.opendir("sub");
  const names = [];
  for await (const entry of dir) {
    assert(entry instanceof fs.Dirent && entry.isFile());
    names.push(entry.name);
  }
  assert.equal(names.join(), "alias");
  assert.throws(() => dir.readSync(), {code:"ERR_DIR_CLOSED"});
  assert.equal(await fsp.readFile("sub/alias","utf8"), "abcdXf");
  await fsp.rm("sub",{recursive:true});
  await fsp.unlink("data");
  console.log("files ok");
  await fsp.writeFile("utf", Readable.from(["-","A","日","B","-"]));
  const input = fs.createReadStream("utf",{start:1,end:5,encoding:"utf8",highWaterMark:1});
  const output = fs.createWriteStream("copy",{highWaterMark:1,flush:true});
  assert(input instanceof fs.ReadStream && output instanceof fs.WriteStream);
  let drains = 0;
  output.on("drain", () => drains++);
  await pipeline(input,output);
  assert(drains > 0 && input.closed && output.closed);
  assert.equal(input.bytesRead,5);
  assert.equal(output.bytesWritten,5);
  assert.equal(fs.readFileSync("copy","utf8"),"A日B");
  const file = await fsp.open("copy","r");
  let text = "";
  for await (const part of file.createReadStream({start:1,end:3,highWaterMark:2,encoding:"utf8"})) text += part;
  assert.equal(text,"日");
  await file.close();
  const writer = fs.createWriteStream("copy",{flags:"r+",start:4,highWaterMark:1});
  const done = new Promise((resolve,reject) => writer.once("close",resolve).once("error",reject));
  assert.equal(writer.write("!"),false);
  writer.end("?");
  await done;
  assert.equal(fs.readFileSync("copy","utf8"),"A日!?");
  const dest = new Writable({write(b,enc,next){next();}});
  await assert.rejects(pipeline(fs.createReadStream("missing"),dest), {code:"ENOENT"});
  assert(dest.destroyed);
  const asset = await fsp.open("/$ibex/asset.txt","r");
  const bytes = Buffer.alloc(3);
  assert.equal((await asset.read(bytes,0,3,2)).bytesRead,3);
  assert.equal(bytes.toString(),"set");
  assert.equal(await asset.readFile("utf8"),"asset");
  await asset.close();
  console.log("streams ok");
}
main().catch(err => {console.error(err.stack);process.exitCode=1;});"#,
    )
    .unwrap();
    let build = crate::compat::trusted(Command::new(ibex_bin()))
        .args([
            "build",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
            "--embed",
        ])
        .arg(&asset)
        .arg(&entry)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let mut source = crate::compat::trusted(Command::new(ibex_bin()));
    source
        .args(["run", "--bundler", "native", "--embed"])
        .arg(&asset)
        .arg(&entry);
    for mut cmd in [source, Command::new(&exe)] {
        let cwd = TempDir::new("file_operations_cwd");
        let result = cmd.current_dir(cwd.path()).output().unwrap();
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{result:?}"
        );
        assert_eq!(result.stdout, b"files ok\nstreams ok\n");
        assert_eq!(
            std::fs::read(cwd.path().join("copy")).unwrap(),
            "A日!?".as_bytes()
        );
    }
}

#[test]
fn node_file_snapshots_reject_pending_requests_and_live_descriptors() {
    let dir = TempDir::new("fs_snapshot");
    let entry = dir.path().join("entry.mjs");
    for start in [
        "fs.readFile('entry.mjs', () => {});",
        "fs.openSync('entry.mjs', 'r');",
        "fs.watch('entry.mjs').unref();",
    ] {
        std::fs::write(
            &entry,
            format!("import fs from 'node:fs'; {start}\nexport function main() {{}}"),
        )
        .unwrap();
        let result = crate::compat::trusted(Command::new(ibex_bin()))
            .current_dir(dir.path())
            .args([
                "build",
                "--snapshot",
                "--bundler",
                "native",
                "--stub",
                env!("CARGO_BIN_EXE_ibex-stub"),
            ])
            .arg(&entry)
            .arg("-o")
            .arg(dir.path().join("snapshot"))
            .output()
            .unwrap();
        assert!(!result.status.success(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("pending filesystem operations or open files"),
            "{result:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn node_file_read_allows_another_turn_to_open_the_fifo_writer() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let dir = TempDir::new("fs_fifo");
    let pipe = dir.path().join("pipe");
    let entry = dir.path().join("fifo.cjs");
    assert!(Command::new("mkfifo").arg(pipe).status().unwrap().success());
    std::fs::write(
        &entry,
        r#"const fs = require('node:fs');
fs.readFile('pipe', 'utf8', (err, data) => {
  if (err) throw err;
  console.log(data);
});
setImmediate(() => fs.writeFile('pipe', 'received', err => {
  if (err) throw err;
}));"#,
    )
    .unwrap();
    // A synchronous read, even from a microtask, would block its own writer.
    let mut child = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .args(["run", "--bundler", "native"])
        .arg(entry)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("file I/O stalled waiting for the writer");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{result:?}"
    );
    assert_eq!(result.stdout, b"received\n");
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — standalone stack formatting
// stays lazy across a snapshot, and frame exclusion is by identity, not by name.
#[test]
fn node_stack_formatter_and_frame_exclusion() {
    let dir = TempDir::new("stack_trace");
    let file = dir.path().join("capture.mjs");
    std::fs::write(
        &file,
        r#"import assert from "node:assert/strict";
const original = Error.prepareStackTrace;
assert.equal(typeof original, "function");
assert.equal(Error.stackTraceLimit, 10);
assert([Error,Date,Date.prototype,Math].every(value => Object.isFrozen(value)));
assert.throws(() => { Error.captureStackTrace = () => {}; }, TypeError);
Error.stackTraceLimit = 2;
function inner() {
  const target = {};
  Error.captureStackTrace(target, inner);
  return [target, new TypeError("bad")];
}
function other() { return inner(); }
function outer() { return other(); }
const [target, error] = outer();
export function main() {
  let calls = 0;
  Error.prepareStackTrace = function(err, sites) {
    assert.equal(this, Error);
    calls++;
    return sites;
  };
  assert.equal(calls, 0);
  const frames = target.stack;
  assert.equal(target.stack, frames);
  assert.equal(frames.map(s=>s.getFunctionName()).join(), "other,outer");
  assert(frames[0].getFileName().endsWith("capture.mjs"));
  assert.equal(frames[0].getLineNumber(), 13);
  assert(frames[0].getColumnNumber() > 0);
  assert.equal(error.stack[0].getFunctionName(), "inner");
  assert.equal(error.stack[0].getThis(), undefined);
  assert.equal(error.stack[0].getFunction(), undefined);
  assert.equal(calls, 2);
  function Example() { Error.captureStackTrace(this); }
  assert.equal(new Example().stack[0].isConstructor(), true);
  const missing = {};
  Error.captureStackTrace(missing, function outer() {});
  assert.equal(missing.stack.length, 0);
  const manual = new Error();
  manual.stack = "override";
  assert.equal(manual.stack, "override");
  assert.equal(calls, 4);
  Error.prepareStackTrace = original;
  Error.stackTraceLimit = 0;
  assert.equal(new Error("hello").stack, "Error: hello");
  console.log("stack ok");
}
"#,
    )
    .unwrap();
    let exe = dir.path().join("stack");
    let entry = dir.path().join("entry.mjs");
    std::fs::write(&entry, "import {main} from './capture.mjs'; main();").unwrap();
    for snapshot in [true, false] {
        let mut build = crate::compat::trusted(Command::new(ibex_bin()));
        build.args([
            "build",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
        ]);
        if snapshot {
            build.arg("--snapshot");
        }
        let output = build
            .arg(if snapshot { &file } else { &entry })
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let result = Command::new(&exe)
            .env("IBEX_GC_STRESS", "1")
            .output()
            .unwrap();
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{result:?}"
        );
        assert_eq!(result.stdout, b"stack ok\n");
    }
}

#[path = "pass12_cli/inline.rs"]
mod inline;
#[path = "pass12_cli/loader.rs"]
mod loader;
#[path = "pass12_cli/rejections.rs"]
mod rejections;

#[path = "pass12_cli/test_runner.rs"]
mod test_runner;

#[path = "pass12_cli/streams.rs"]
mod streams;
#[path = "pass12_cli/readline.rs"]
mod readline;

#[path = "pass12_cli/vm.rs"]
mod vm;

#[path = "pass12_cli/console.rs"]
mod console;

#[path = "pass12_cli/assertions.rs"]
mod assertions;

#[cfg(unix)]
#[path = "pass12_cli/files.rs"]
mod files;

#[cfg(unix)]
#[path = "pass12_cli/cluster.rs"]
mod cluster;
