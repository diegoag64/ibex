//! @ref LLP 0019.003#6-source-loader — commands share the launch directory's
//! module records with preloads. Only the parent evaluates the command text.
use super::{Command, TempDir, ibex_bin};
use std::{fs, io::Write, process::Stdio};

fn run(dir: &TempDir, args: &[&str], input: Option<&str>) -> String {
    let mut child = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(text) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

// @ref LLP 0019.003#6-source-loader — resolve the original argument as a
// filesystem path after preloads. Only the selected file is a cache key.
#[test]
fn launch_directory_and_file_candidates_keep_the_requested_argument() {
    let dir = TempDir::new("main-lookup");
    let write = |file: &str, text: &str| fs::write(dir.path().join(file), text).unwrap();
    fs::create_dir_all(dir.path().join("app/lib")).unwrap();
    write("app/package.json", r#"{"main":"lib","exports":"./missing.js"}"#);
    write("app/lib/index.js", r#"
const assert = require('node:assert/strict');
assert.equal(process.argv[1], require("node:path").resolve("app"));
assert.equal(require.main, module);
assert.equal(require.cache[__filename], module);
console.log(module.id, process.argv[2]);
"#);
    assert_eq!(run(&dir, &["./app/lib/../", "arg"], None), ". arg\n");
    write("app.js", "console.log('file')");
    assert_eq!(run(&dir, &["app/"], None), "file\n");
    write("package.json", r#"{"type":"module","main":"start.here"}"#);
    write("start.here.js", "console.log(import.meta.main, process.argv[1] === process.cwd())");
    assert_eq!(run(&dir, &["."], None), "true true\n");
    write("pre.cjs", "require.extensions['.custom'] = m => console.log(m.id)");
    write("cli.custom", "invalid JS");
    assert_eq!(run(&dir, &["-r", "./pre.cjs", "cli"], None), ".\n");
    write("app/lib/plain.ts", "const value: number = 42; console.log(value, module === require.main)");
    assert_eq!(run(&dir, &["app/lib/plain.ts"], None), "42 true\n");
    for request in ["missing.mjs", "app/lib/plain"] {
        let out = crate::compat::trusted(Command::new(ibex_bin())).current_dir(dir.path()).arg(request).output().unwrap();
        let message = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(1), "{message}");
        assert!(message.contains("MODULE_NOT_FOUND") && message.contains("Cannot find module")
            && message.contains(&request.replace('/', std::path::MAIN_SEPARATOR_STR)), "{message}");
    }
}

#[cfg(unix)]
#[test]
fn launch_linked_entry_and_dependency_paths_are_independent() {
    use std::os::unix::fs::symlink;
    let dir = TempDir::new("main-links");
    let root = dir.path();
    fs::write(root.join("main.mjs"), r#"
import {file} from './link.mjs';
import assert from 'node:assert/strict';
assert.equal(import.meta.resolve('./link.mjs'), file);
assert.equal((await import(process.argv[2])).file, file);
console.log(import.meta.filename.endsWith('/alias.mjs'), file.endsWith('/link.mjs'));
"#).unwrap();
    fs::write(root.join("real.mjs"), "export const file = import.meta.url").unwrap();
    symlink("main.mjs", root.join("alias.mjs")).unwrap();
    symlink("real.mjs", root.join("link.mjs")).unwrap();
    let main = "--preserve-symlinks-main";
    let deps = "--preserve-symlinks";
    for (flags, expected) in [
        (vec![], "false false\n"), (vec![main], "true false\n"),
        (vec![deps], "false true\n"), (vec![main, deps], "true true\n"),
    ] {
        assert_eq!(run(&dir, &[&flags[..], &["alias.mjs", "./link.mjs"]].concat(), None), expected);
    }
    fs::create_dir_all(root.join("app/node_modules")).unwrap();
    fs::write(root.join("app/node_modules/peer.js"), "module.exports = 42").unwrap();
    fs::write(root.join("page.cjs"), "module.exports = require('peer')").unwrap();
    symlink("../../page.cjs", root.join("app/node_modules/page.cjs")).unwrap();
    let invoke = |flags: &[&str]| crate::compat::trusted(Command::new(ibex_bin())).current_dir(root.join("app"))
        .env("NODE_OPTIONS", deps).args(flags).args(["-p","require('./node_modules/page.cjs')"])
        .output().unwrap();
    let out = invoke(&[]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"42\n");
    let out = invoke(&["--no-preserve-symlinks"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stderr).unwrap().contains("Cannot find module 'peer'"));
}

#[test]
fn strip_types_controls_command_text_and_file_resolution_separately() {
    let dir = TempDir::new("strip-types");
    let write = |file: &str, text: &str| fs::write(dir.path().join(file), text).unwrap();
    write("plain.ts", "module.exports = 42");
    write("typed.ts", "const value: number = 7; module.exports = value");
    write("parent.mjs", "import './plain.ts'");
    let check = r#"
const assert = require("node:assert/strict");
assert.equal(process.features.typescript, false);
assert.equal(require("./plain.ts"), 42);
assert.throws(() => require("./typed.ts"), SyntaxError);
assert.throws(() => require.resolve("./plain"), {code:"MODULE_NOT_FOUND"});
assert.throws(() => require.resolve("./plain.js"), {code:"MODULE_NOT_FOUND"});
Promise.all(["./plain.ts","./plain.ts?q","./parent.mjs"].map(async spec => {
  await assert.rejects(import(spec), {name:"TypeError",code:"ERR_UNKNOWN_FILE_EXTENSION"});
})).then(() => console.log("ok"));
"#;
    write("check.cjs", check);
    let off = "--no-experimental-strip-types";
    assert_eq!(run(&dir, &["--strip-types", off, "check.cjs"], None), "ok\n");
    assert_eq!(run(&dir, &[off, "--input-type=commonjs", "-e", check], None), "ok\n");
    let expr = "(()=>{try{return require('./typed.ts')}catch(e){return e.name}})()";
    assert_eq!(run(&dir, &["--no-strip-types", "-p", expr], None), "SyntaxError\n");
    let text = "const x: number = 42; console.log(x)";
    assert_eq!(run(&dir, &[off, "--experimental-strip-types", "--input-type=module-typescript", "-"], Some(text)), "42\n");
    for args in [
        vec![off, "-e", text],
        vec!["--input-type=commonjs", "-e", text],
        vec!["--input-type=module", "-e", text],
        vec![off, "--input-type=module-typescript", "-e", text],
    ] {
        let out = crate::compat::trusted(Command::new(ibex_bin())).current_dir(dir.path()).args(&args).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{args:?} {out:?}");
    }
}

#[test]
fn loader_format_selects_syntax_per_module_even_with_stripping_disabled() {
    let dir = TempDir::new("loader-syntax");
    let write = |file: &str, text: &str| fs::write(dir.path().join(file), text).unwrap();
    write("package.json", r#"{"type":"module"}"#);
    write("raw.ts", "export const n: number = 41");
    write("typed.js", "export const n: number = 42");
    write("loader.cjs", r#"
require("node:module").registerHooks({
  load(url, context, next) {
    if (url.endsWith("/raw.ts")) return next(url, {...context, format:"module"});
    if (url.endsWith("/typed.js")) return next(url, {...context, format:"module-typescript"});
    return next(url, context);
  }
});
"#);
    write("main.mjs", r#"
import assert from "node:assert/strict";
import { n } from "./typed.js";
await assert.rejects(import("./raw.ts"), SyntaxError);
console.log(n);
"#);
    for flag in ["--strip-types", "--no-strip-types"] {
        assert_eq!(run(&dir, &[flag, "-r", "./loader.cjs", "main.mjs"], None), "42\n");
    }
    let out = crate::compat::trusted(Command::new(ibex_bin())).current_dir(dir.path())
        .env("NODE_OPTIONS", "--no-strip-types").arg("raw.ts").output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("ERR_UNKNOWN_FILE_EXTENSION"), "{out:?}");
}

// @ref LLP 0019.003#6-source-loader — the flags install one loader chain before
// static resolution, including for virtual entry points and command text.
#[cfg(feature = "workers")]
#[test]
fn cli_loaders_transform_virtual_entries_and_static_command_imports() {
    let dir = TempDir::new("cli-loaders");
    let write = |file: &str, text: &str| fs::write(dir.path().join(file), text).unwrap();
    write("setup.cjs", r#"
const {isInternalThread} = require("node:worker_threads");
if (globalThis.setup) throw Error("duplicate preload");
globalThis.setup = isInternalThread ? "loader" : "app";
"#);
    write("a.mjs", r#"
import assert from "node:assert/strict";
assert.equal(globalThis.setup, "loader");
assert.equal(typeof import.meta.resolve, "undefined");
let ready = false;
export async function initialize() {
  assert.equal(this, undefined);
  await new Promise(r => setImmediate(r));
  ready = true;
}
export function resolve(spec, ctx, next) {
  assert.ok(ready && ctx.conditions.includes("custom"));
  assert.deepEqual(Reflect.ownKeys(ctx), ["conditions","importAttributes","parentURL","importAssertions"]);
  if (spec === "calc") return {shortCircuit:true,url:"virtual:calc"};
  if (spec.endsWith("/missing")) {
    assert.equal(ctx.parentURL, undefined);
    return {shortCircuit:true,url:"file:///virtual/app.mjs",format:"module"};
  }
  return next(spec);
}
export function load(url, ctx, next) {
  if (url === "virtual:calc") {
    assert.equal(ctx.fromSecondLoader, 40);
    assert.equal(next.name, "nextLoad");
    return {shortCircuit:true,format:"module",source:"export default " + ctx.fromSecondLoader};
  }
  if (url === "file:///virtual/app.mjs") {
    const source = 'import n from "calc";console.log(n,setup,import.meta.main,import.meta.url)';
    return {shortCircuit:true,format:"module",source:Buffer.from(source)};
  }
  return next(url);
}
"#);
    write("b.mjs", r#"
export async function load(url, ctx, next) {
  const result = await next(url, {...ctx, fromSecondLoader: 40});
  if (url === "virtual:calc") result.source += "+2";
  return result;
}
"#);
    write("pre.mjs", r#"
import n from "calc";
globalThis.setup += n;
"#);
    let flags = [
        "--no-warnings", "--import", "./pre.mjs", "--loader=./a.mjs",
        "--experimental-loader", "./b.mjs", "-r", "./setup.cjs", "-C", "custom",
    ];
    let launch = |args: &[&str], input| run(&dir, &[&flags[..], args].concat(), input);
    assert_eq!(launch(&["missing"], None), "42 app42 true file:///virtual/app.mjs\n");
    let text = "import n from 'calc';console.log(n, setup, import.meta.main)";
    assert_eq!(launch(&["--input-type=module", "-e", text], None), "42 app42 true\n");
    assert_eq!(launch(&["--input-type=module", "-"], Some(text)), "42 app42 true\n");
    write("tool.js", "console.log('sibling');");
    let script = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .env("NODE_OPTIONS", "--no-warnings")
        .arg("tool")
        .output()
        .unwrap();
    assert!(script.status.success() && script.stderr.is_empty(), "{script:?}");
    assert_eq!(script.stdout, b"sibling\n");
    let err = crate::compat::trusted(Command::new(ibex_bin())).arg("--loader=").output().unwrap();
    assert_eq!(err.status.code(), Some(9), "{err:?}");
}

#[cfg(feature = "workers")]
#[test]
fn loader_idle_distinguishes_background_imports_from_top_level_await() {
    let dir = TempDir::new("loader-idle");
    fs::write(dir.path().join("load.mjs"), r#"
export function resolve(spec, ctx, next) {
  if (spec === "pending") return new Promise(() => {});
  return next(spec);
}
"#).unwrap();
    fs::write(dir.path().join("main.mjs"), r#"
const task = import("pending");
console.log("started");
if (process.argv[2] === "resume") {
  const idle = new Promise(r => process.once("beforeExit", () => r(42)));
  console.log(await Promise.race([task, idle]));
} else if (process.argv[2] === "await") await task;
"#).unwrap();
    for (mode, code, stdout) in [
        ("background", 0, "started\n"),
        ("await", 13, "started\n"),
        ("resume", 0, "started\n42\n"),
    ] {
        let out = crate::compat::trusted(Command::new(ibex_bin()))
            .current_dir(dir.path())
            .env("NODE_OPTIONS", "--no-warnings --loader ./load.mjs")
            .args(["main.mjs", mode])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{mode}: {out:?}");
        assert!(out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, stdout.as_bytes());
    }
}

#[test]
fn require_preload_can_replace_the_commonjs_entry() {
    let dir = TempDir::new("require-entry");
    fs::write(dir.path().join("setup.cjs"), r#"
require("node:module").registerHooks({
  load(url, context, next) {
    if (url.endsWith("/main.cjs"))
      return {shortCircuit:true,format:"commonjs",source:"console.log(require.main === module)"};
    return next(url);
  }
});
"#).unwrap();
    fs::write(dir.path().join("main.cjs"), "throw Error('unmodified')").unwrap();
    assert_eq!(run(&dir, &["-r", "./setup.cjs", "main.cjs"], None), "true\n");
}

#[test]
fn command_requires_share_cache_and_preserve_option_order() {
    let dir = TempDir::new("command");
    fs::write(
        dir.path().join("pre.cjs"),
        r#"
console.log(module.isPreloading, module.parent.id, typeof globalThis.require, typeof globalThis.os);
globalThis.pre = module.exports = {value: 42};
require("node:module").registerHooks({
  resolve(name, ctx, next) { return next(name === "alias" ? "./pre.cjs" : name, ctx); }
});
"#,
    )
    .unwrap();
    let code = r#"
const req = require;
const name = process.argv[1];
const {strictEqual: eq} = require("node:assert");
eq(req(name), pre);
eq(req.cache[req.resolve(name)].exports, pre);
eq(require("alias"), pre);
eq(process._eval, process.execArgv[1]);
eq(module, globalThis.module);
eq(require.main, undefined);
console.log(module.id, this === globalThis, module.isPreloading, pre.value);
console.log(process.execArgv.map(v => v === process._eval ? "code" : v).join(" "));
console.log(process.argv.slice(1).join(" "));
"#;
    let args = [
        "-e",
        code,
        "-r",
        "./pre.cjs",
        "--",
        "./pre.cjs",
        "--import",
        "guest",
    ];
    assert_eq!(
        run(&dir, &args, None),
        "true internal/preload undefined undefined\n[eval] true false 42\n-e code -r ./pre.cjs\n./pre.cjs --import guest\n"
    );
}

#[test]
fn async_preload_completes_before_print_and_shares_the_es_module() {
    let dir = TempDir::new("command-async");
    fs::write(
        dir.path().join("async.mjs"),
        r#"
await new Promise(done => setTimeout(done, 2));
console.log("loaded", typeof globalThis.os);
globalThis.ready = 42;
export const instance = globalThis.instance = {};
"#,
    )
    .unwrap();
    let print = ["--import=./async.mjs", "-p", "-e", "ready;"];
    assert_eq!(run(&dir, &print, None), "loaded undefined\n42\n");
    let code = r#"
import {instance} from "./async.mjs";
const other = await import(process.argv[1]);
console.log(instance === globalThis.instance, other.instance === instance, typeof require,
            typeof os, import.meta.main, import.meta.url.endsWith("/[eval1]"));
"#;
    let args = [
        "--input-type",
        "module",
        "--import",
        "./async.mjs",
        "-e",
        code,
        "./async.mjs",
    ];
    assert_eq!(
        run(&dir, &args, None),
        "loaded undefined\ntrue true undefined object true true\n"
    );
    assert_eq!(run(&dir, &["--print", "--eval=-0"], None), "-0\n");
}

#[test]
fn explicit_and_piped_stdin_have_distinct_argument_boundaries() {
    let dir = TempDir::new("command-stdin");
    fs::write(
        dir.path().join("env.cjs"),
        "globalThis.loaded = module.exports = {};",
    )
    .unwrap();
    let text = r#"
const name: string = "./env.cjs";
console.log(process.argv.slice(1).join(","), module.id, typeof globalThis.os,
    require(name) === globalThis.loaded, process._eval.includes("const name: string"));
"#;
    for (args, argv) in [
        (
            vec!["-r", "./env.cjs", "-", "first", "--second"],
            "-,first,--second",
        ),
        (vec!["--require=./env.cjs"], ""),
    ] {
        assert_eq!(
            run(&dir, &args, Some(text)),
            format!("{argv} [stdin] undefined true true\n")
        );
    }
    assert_eq!(
        run(&dir, &[], Some("console.log(process.argv.length)")),
        "1\n"
    );
    assert_eq!(
        run(
            &dir,
            &["--input-type=module"],
            Some("console.log(typeof require, import.meta.main)")
        ),
        "undefined true\n"
    );
}

#[test]
fn command_conditions_match_preload_and_dynamic_resolution() {
    let dir = TempDir::new("command-pkg");
    let pkg = dir.path().join("node_modules/pkg");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("package.json"),
        r#"{"exports":{"dev":"./dev.cjs","default":"./prod.cjs"}}"#,
    )
    .unwrap();
    fs::write(
        pkg.join("dev.cjs"),
        "module.exports = globalThis.first = {value: 42}",
    )
    .unwrap();
    fs::write(pkg.join("prod.cjs"), "throw new Error('wrong branch')").unwrap();
    let expr = "require('pkg') === first && require(process.argv[1]).value";
    let args = ["-r", "pkg", "--conditions=dev", "--print", expr, "pkg"];
    assert_eq!(run(&dir, &args, None), "42\n");
    let import = "import value from 'pkg'; console.log(value === first, value.value)";
    let args = [
        "-C",
        "dev",
        "-r",
        "pkg",
        "--input-type=module",
        "-e",
        import,
    ];
    assert_eq!(run(&dir, &args, None), "true 42\n");
}

#[cfg(unix)]
#[test]
fn fork_from_eval_inherits_setup_without_replaying_the_parent() {
    let dir = TempDir::new("command-fork");
    fs::write(dir.path().join("setup.cjs"), "globalThis.ready = 42").unwrap();
    fs::write(
        dir.path().join("child.cjs"),
        "console.log(ready, process.execArgv.join(' '))",
    )
    .unwrap();
    let code = r#"
if (process.argv.length !== 1) throw new Error("replayed parent eval");
require("node:child_process").fork("./child.cjs");
"#;
    assert_eq!(
        run(&dir, &["-r", "./setup.cjs", "-e", code], None),
        "42 -r ./setup.cjs\n"
    );
}

#[test]
fn input_type_rejects_incompatible_modes() {
    for (args, message) in [
        (
            vec!["--input-type=module", "--print", "42"],
            "ERR_EVAL_ESM_CANNOT_PRINT",
        ),
        (
            vec!["--input-type=commonjs", "-e", "import 'node:path'"],
            "outside a module",
        ),
        (
            vec!["--input-type", "module", "app.js"],
            "ERR_INPUT_TYPE_NOT_ALLOWED",
        ),
        (
            vec!["--input-type=unknown", "-e", "42"],
            "Invalid --input-type",
        ),
    ] {
        let out = crate::compat::trusted(Command::new(ibex_bin())).args(args).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(message),
            "{out:?}"
        );
    }
}

#[test]
fn inline_programs_cannot_load_file_only_script_compilers() {
    let dir = TempDir::new("inline-context");
    let source = r#"
const assert = require("node:assert/strict");
assert.throws(() => require("repl"), /unsupported Node built-in node:repl/);
assert.throws(() => require("node:vm"), /unsupported Node built-in node:vm/);
for (const name of ["vm","repl"]) {
  assert.equal(process.getBuiltinModule(name),undefined);
  assert.throws(() => require(name), /unsupported Node built-in/);
}
console.log("ok");
"#;
    assert_eq!(run(&dir, &["-e", source], None), "ok\n");
    assert_eq!(run(&dir, &["-"], Some(source)), "ok\n");
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — a patch changes
// the default immediately. Existing named imports wait for an explicit sync.
#[test]
fn sync_builtin_exports_updates_named_imports_without_changing_the_keys() {
    let dir = TempDir::new("sync-builtin");
    let source = r#"
import assert from "node:assert/strict";
import {createRequire, syncBuiltinESMExports as sync} from "node:module";
import {readFileSync as read} from "node:fs";
import * as ns from "fs";
const require = createRequire(import.meta.url);
const fs = require("fs");
const original = read;
assert.equal(require("module").syncBuiltinESMExports, sync);
assert.equal(ns.default, fs);
const replacement = () => "patched";
fs.readFileSync = replacement;
fs.extra = 1;
assert.equal(read, original);
assert.equal(sync(), undefined);
assert.equal(read(), "patched");
assert.equal(ns.readFileSync, replacement);
assert.ok(!("extra" in ns));
delete fs.readFileSync;
assert.equal(read, replacement);
sync();
assert.ok("readFileSync" in ns);
assert.equal(read, undefined);
let count = 0;
Object.defineProperty(fs, "readFileSync", {configurable:true, get() { return ++count; }});
sync();
assert.equal(read, 1);
assert.equal(ns.readFileSync, 1);
sync();
assert.equal(read, 2);
Object.defineProperty(fs, "readFileSync", {value:original});
sync();
assert.equal(read, original);
console.log("ok");
"#;
    assert_eq!(run(&dir, &["--input-type=module", "-e", source], None), "ok\n");
}

#[test]
fn computed_builtin_import_shares_bindings_with_a_later_graph() {
    let dir = TempDir::new("sync-later");
    fs::write(
        dir.path().join("later.mjs"),
        r#"export * as fs from "node:fs"; export { readFile as read } from "node:fs";"#,
    )
    .unwrap();
    let source = r#"
const assert = require("node:assert/strict");
const {syncBuiltinESMExports:sync} = require("module");
const fs = require("fs");
const original = fs.readFile;
let reads = 0;
Object.defineProperty(fs, "readFile", {configurable:true, get() { reads++; return original; }});
sync();
assert.equal(reads, 0);
(async () => {
  const id = "fs";
  const ns = await import(id);
  const name = "./later.mjs";
  const later = await import(name);
  assert.equal(later.fs, ns);
  assert.equal(later.read, original);
  assert.equal(reads, 1);
  const patch = () => 42;
  Object.defineProperty(fs, "readFile", {value:patch});
  assert.equal(later.read, original);
  sync();
  assert.equal(ns.readFile, patch);
  assert.equal(later.read(), 42);
  console.log("ok");
})();
"#;
    assert_eq!(run(&dir, &["-e", source], None), "ok\n");
}

#[test]
fn a_loaded_file_url_survives_unlink_but_a_resolution_miss_can_retry() {
    let dir = TempDir::new("import-unlink");
    let source = r#"
import assert from "node:assert/strict";
import {writeFileSync,unlinkSync} from "node:fs";
const file = new URL("./transient.mjs", import.meta.url);
await assert.rejects(import(file), {code:"ERR_MODULE_NOT_FOUND"});
writeFileSync(file, "export const value = {}");
const first = await import(file);
unlinkSync(file);
assert.equal(await import(file), first);
const name = "./transient.mjs";
await assert.rejects(import(name), {code:"ERR_MODULE_NOT_FOUND"});
await assert.rejects(import(file, {with:{type:"json"}}), {code:"ERR_MODULE_NOT_FOUND"});
writeFileSync(file, "throw Error('unexpected reload')");
assert.equal((await import(name)).value, first.value);
await assert.rejects(import(file, {with:{type:"json"}}), {code:"ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE"});
unlinkSync(file);
const scheme = "custom:transient";
await assert.rejects(import(scheme), {code:"ERR_UNSUPPORTED_ESM_URL_SCHEME"});
console.log("ok");
"#;
    assert_eq!(run(&dir, &["--input-type=module", "-e", source], None), "ok\n");
}

// @ref LLP 0019.003#6-source-loader — a metadata query must not enter
// the target or a user hook, even for a private package subpath.
#[test]
fn package_json_lookup_distinguishes_roots_from_file_scopes() {
    let dir = TempDir::new("find-package-json");
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    for path in [
        "node_modules/@scope/pkg/dist",
        "node_modules/empty",
        "broken",
    ] {
        fs::create_dir_all(dir.path().join(path)).unwrap();
    }
    write("package.json", r#"{"name":"self","exports":"./main.mjs"}"#);
    write("broken/package.json", "invalid");
    write("node_modules/empty/data", "");
    write(
        "node_modules/@scope/pkg/package.json",
        r#"{"exports":"./dist/index.js"}"#,
    );
    write(
        "node_modules/@scope/pkg/dist/package.json",
        r#"{"type":"module"}"#,
    );
    write(
        "node_modules/@scope/pkg/dist/index.js",
        "throw Error('executed!')",
    );
    write(
        "main.mjs",
        r#"
import assert from "node:assert/strict";
import Module, {createRequire, findPackageJSON as find} from "node:module";
import {resolve} from "node:path";
const base = import.meta.url;
const require = createRequire(base);
assert.equal(require("module").findPackageJSON, find);
assert.throws(() => find(), {code:"ERR_MISSING_ARGS"});
assert.throws(() => find("pkg", {}), {code:"ERR_INVALID_ARG_TYPE"});
assert.throws(() => find("missing", base), {code:"ERR_MODULE_NOT_FOUND"});
assert.throws(() => find("./absent.mjs", base), {code:"ERR_MODULE_NOT_FOUND"});
assert.throws(() => find("./%2fsecret", base), {code:"ERR_INVALID_MODULE_SPECIFIER"});
assert.throws(() => find("./broken/", base), {code:"ERR_INVALID_PACKAGE_CONFIG"});
const root = resolve("node_modules/@scope/pkg/package.json");
const nested = resolve("node_modules/@scope/pkg/dist/package.json");
const url = new URL("./node_modules/@scope/pkg/dist/index.js?query#hash", base);
assert.equal(find("@scope/pkg/private", base), root);
assert.equal(find("@scope/pkg", import.meta.filename), root);
assert.equal(find(url), nested);
assert.equal(find(url.href), nested);
assert.equal(find(".", url), nested);
assert.equal(find("self", base), resolve("package.json"));
assert.equal(find("empty", base), resolve("node_modules/empty/package.json"));
assert.equal(find("./node_modules/empty/data", base), resolve("node_modules/empty/data"));
if (Module.registerHooks) {
  assert.equal(find(import.meta.resolve("@scope/pkg")), nested);
  assert.throws(() => require.resolve("@scope/pkg/private"), {code:"ERR_PACKAGE_PATH_NOT_EXPORTED"});
  const hook = Module.registerHooks({resolve() { throw Error("entered user hook"); }});
  assert.equal(find("@scope/pkg", base), root);
  assert.equal(find(url), nested);
  hook.deregister();
}
console.log("found");
"#,
    );
    assert_eq!(run(&dir, &["main.mjs"], None), "found\n");
    let path = dir.path().join("lookup");
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .args([
            "build",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
        ])
        .args(["main.mjs", "-o"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let out = Command::new(path).current_dir(dir.path()).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"found\n");
}

#[test]
fn package_json_main_and_conditions_match_static_and_runtime_imports() {
    let dir = TempDir::new("package-main");
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    for path in [
        "node_modules/legacy",
        "node_modules/forward",
        "node_modules/conditional",
    ] {
        fs::create_dir_all(dir.path().join(path)).unwrap();
    }
    write(
        "node_modules/legacy/package.json",
        r#"{"main":"./node.cjs","module":"./bundle.mjs"}"#,
    );
    write(
        "node_modules/legacy/node.cjs",
        "module.exports = {name:'main'}",
    );
    write(
        "node_modules/legacy/bundle.mjs",
        "throw Error('bundler only')",
    );
    let main = dir
        .path()
        .join("node_modules/legacy/node.cjs")
        .canonicalize()
        .unwrap();
    write(
        "node_modules/forward/package.json",
        &format!(r#"{{"main":{main:?}}}"#),
    );
    write("node_modules/forward/index.js", "throw Error('fallback')");
    write(
        "node_modules/conditional/package.json",
        r#"{"exports":{"module":"./bundle.cjs","node-addons":"./node.cjs","default":"./other.cjs"}}"#,
    );
    write(
        "node_modules/conditional/node.cjs",
        "module.exports = 'addons'",
    );
    write(
        "node_modules/conditional/bundle.cjs",
        "module.exports = 'module'",
    );
    write(
        "node_modules/conditional/other.cjs",
        "module.exports = 'default'",
    );
    write(
        "entry.mjs",
        r#"
import assert from "node:assert/strict";
import legacy from "legacy";
import forwarded from "forward";
import condition from "conditional";
import {createRequire,findPackageJSON} from "node:module";
import {resolve} from "node:path";
import {pathToFileURL} from "node:url";
const require = createRequire(import.meta.url);
for (const [name, value] of [["legacy",legacy],["forward",forwarded],["conditional",condition]]) {
  assert.equal(value,require(name));
  assert.equal(value,(await import(name)).default);
  assert.equal(import.meta.resolve(name),pathToFileURL(require.resolve(name)).href);
}
assert.equal(legacy,forwarded);
assert.equal(legacy.name,"main");
assert.equal(condition,"addons");
assert.equal(findPackageJSON("forward",import.meta.url),resolve("node_modules/forward/package.json"));
assert.equal(findPackageJSON(import.meta.resolve("forward")),resolve("node_modules/legacy/package.json"));
console.log("shared");
"#,
    );
    assert_eq!(run(&dir, &["entry.mjs"], None), "shared\n");
    let src = "import value from 'conditional'; console.log(value)";
    assert_eq!(
        run(
            &dir,
            &["-C", "module", "--input-type=module", "-e", src],
            None
        ),
        "module\n"
    );
}

// @ref LLP 0019.003#6-source-loader — test the process environment before
// compilation, including eager imports and the automatic bundler retry.
#[test]
fn node_path_is_only_for_commonjs() {
    let dir = TempDir::new("commonjs-node-path");
    let roots = dir.path().join("external");
    fs::create_dir_all(roots.join("local-extra")).unwrap();
    fs::write(
        roots.join("local-extra/index.js"),
        "module.exports = {value:'shadow'}",
    )
    .unwrap();
    fs::write(
        dir.path().join("check.mjs"),
        r#"
import assert from "node:assert/strict";
import Module, {createRequire, globalPaths} from "node:module";
const require = createRequire(import.meta.url);
const name = "local-" + "extra";
assert.equal(globalPaths[0], process.env.NODE_PATH);
const file = require.resolve(name);
assert.equal(require("local-extra").value, "shadow");
for (const spec of [name, name + "/asset.svg"])
  assert.throws(() => import.meta.resolve(spec), {code:"ERR_MODULE_NOT_FOUND"});
await assert.rejects(import(name), {code:"ERR_MODULE_NOT_FOUND"});
await assert.rejects(import("local-extra"), {code:"ERR_MODULE_NOT_FOUND"});
delete require.cache[file];
delete process.env.NODE_PATH;
Module._initPaths();
assert.throws(() => require.resolve(name), {code:"MODULE_NOT_FOUND"});
assert.throws(() => require("local-extra"), {code:"MODULE_NOT_FOUND"});
console.log("ok");
"#,
    )
    .unwrap();
    fs::write(dir.path().join("static.mjs"), "import 'local-extra';").unwrap();
    let check = |entry: &str, bundler: &str| {
        crate::compat::trusted(Command::new(ibex_bin()))
            .current_dir(dir.path())
            .env("NODE_PATH", &roots)
            .args(["--bundler", bundler, entry])
            .output()
            .unwrap()
    };
    let out = check("check.mjs", "auto");
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
    for mode in ["native", "auto"] {
        if mode == "auto" && Command::new("bun").arg("--version").output().is_err() {
            continue;
        }
        let out = check("static.mjs", mode);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("local-extra"),
            "{out:?}"
        );
    }
}

// @ref LLP 0019.003#6-source-loader — search roots and wrappers can
// change after the compiler has bound a literal require to a real file.
#[test]
fn commonjs_lookup_and_interception() {
    let dir = TempDir::new("commonjs-lookup");
    let write = |file: &str, source: &str| fs::write(dir.path().join(file), source).unwrap();
    for path in ["node_modules/pkg", "shared/pkg"] {
        fs::create_dir_all(dir.path().join(path)).unwrap();
    }
    write("node_modules/pkg/index.js", "module.exports={name:'local'}");
    write("shared/pkg/index.js", "module.exports={name:'shared'}");
    write(
        "shared/pkg/package.json",
        r#"{"exports":{".":"./index.js"}}"#,
    );
    write("shared/pkg/private.js", "throw Error('hidden')");
    write("shared/extra.js", "module.exports={}");
    write("value.js", "module.exports={name:'value'}");
    write("substitute.js", "module.exports={name:'alias'}");
    write("child.js", "module.exports=require('./value').name");
    write("custom.data.txt", "asset");
    write(
        "main.cjs",
        r#"
const assert = require("node:assert/strict");
const Module = require("node:module");
const {resolve} = require("node:path");
const {createRequire} = Module;
const root = resolve("shared");
const file = resolve("shared/pkg/index.js");
const v = require("pkg");
assert.equal(v.name,"local");
delete require.cache[require.resolve("pkg")];
module.paths.unshift(root);
assert.equal(require.resolve("pkg"),file);
assert.equal(require("pkg").name,"shared");
assert.throws(()=>require("pkg/private"),{code:"ERR_PACKAGE_PATH_NOT_EXPORTED"});
delete require.cache[file];
module.paths.shift();
assert.equal(require("pkg").name,"local");

const {delimiter, sep} = require("node:path");
process.env.NODE_PATH = [root, "", resolve("other"), ""].join(delimiter);
Module._initPaths();
assert.equal(Module.globalPaths.shift(),root);
assert.equal(Module.globalPaths.shift(),resolve("other"));
assert.deepEqual(require.resolve.paths("." + sep + "value"), [__dirname]);
assert.equal(require.resolve("." + sep + "value"), resolve("value.js"));
assert.equal(require.resolve.paths("fs"),null);
assert.deepEqual(require.resolve.paths("./file"),[__dirname]);
assert.equal(require.resolve.paths("extra")[module.paths.length],root);
assert.equal(Module._findPath("pkg",[root]),file);
assert.equal(Module._resolveFilename("extra",module),resolve("shared/extra.js"));
assert.throws(()=>require.resolve("extra",{paths:[]}),{code:"MODULE_NOT_FOUND"});
const from = createRequire(resolve("other/start.cjs"));
assert.equal(from("extra"),require("extra"));
assert.throws(()=>require(""),{code:"ERR_INVALID_ARG_VALUE"});
assert.throws(()=>require(null),{code:"ERR_INVALID_ARG_TYPE"});

const original = Module._resolveFilename;
Module._resolveFilename = function(id, parent, main, options) {
  if (id === "./value") id = "./substitute";
  return original.call(this,id,parent,main,options);
};
const alias = require("./value");
assert.equal(alias.name,"alias");
Module._resolveFilename = original;
assert.equal(require.resolve("./value"),resolve("value.js"));
assert.equal(require("./value"),alias);
delete require.cache[resolve("substitute.js")];
assert.equal(require("./value").name,"value");

const calls = [];
const load = Module._load, proto = Module.prototype.require;
Module.prototype.require = function(id) {
  if (id === "./child") assert.equal(this,module);
  calls.push("require " + id);
  return proto.call(this,id);
};
Module._load = function(id,parent,main) {
  calls.push("load " + id);
  if (id === "./value") return {name:"mock"};
  return load.call(this,id,parent,main);
};
assert.equal(require("./child"),"mock");
assert.deepEqual(calls,["require ./child","load ./child","require ./value","load ./value"]);
Module.prototype.require = proto;
Module._load = load;
assert.equal(require("./value").name,"value");

require.extensions[".txt"] = () => { throw Error("short suffix"); };
require.extensions[".data.txt"] = (mod, file) => { mod.exports = file; };
assert.equal(require("./custom"),resolve("custom.data.txt"));
console.log("ok");
"#,
    );
    assert_eq!(run(&dir, &["main.cjs"], None), "ok\n");
}

#[test]
fn preload_and_launcher_extensions_receive_the_original_main_source() {
    let dir = TempDir::new("entry-extensions");
    let write = |file: &str, text: &str| fs::write(dir.path().join(file), text).unwrap();
    write(
        "setup.cjs",
        r#"
const assert = require("node:assert/strict");
const Module = require("node:module");
assert.ok(module.isPreloading);
assert.throws(() => Module._preloadModules(["./nested.cjs"]), /nested/);
assert.ok(module.isPreloading);
Module._preloadModules(["./ready.cjs","./ready.cjs"]);
require.extensions[".ts"] = (mod,file) => {
  assert.equal(mod.id,".");
  assert.equal(mod.isPreloading,false);
  assert.equal(process.mainModule,mod);
  const source = require("node:fs").readFileSync(file,"utf8");
  assert.match(source,/export const x: number/);
  mod._compile("console.log('compiled', require.main === module, globalThis.ready)",file);
};
"#,
    );
    write("nested.cjs", r#"if (module.isPreloading) throw Error("nested");"#);
    write("ready.cjs", r#"globalThis.ready = (globalThis.ready || 0) + 1;"#);
    write(
        "launcher.cjs",
        r#"
process.argv[1] = require.resolve("./entry.ts"); require("node:module").runMain();
"#,
    );
    write("entry.ts", r#"export const x: number = 41; throw Error("untransformed");"#);
    for file in ["entry.ts", "launcher.cjs"] {
        let out = run(&dir, &["-r", "./setup.cjs", file], None);
        assert_eq!(out, "compiled true 1\n");
    }
}

// @ref LLP 0019.003#6-source-loader — the cache must start between a
// launcher's enable call and its first literal require, even without flags.
#[test]
fn compile_cache_programmatic_activation_and_flush() {
    let dir = TempDir::new("cache-api");
    fs::write(dir.path().join("launcher.cjs"), r#"
const m = require("node:module");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const status = m.constants.compileCacheStatus;
assert.equal(Object.getPrototypeOf(status),null);
assert(Object.isFrozen(status) && Object.isFrozen(m.constants));
assert.equal(m.getCompileCacheDir(),undefined);
assert.equal(m.flushCompileCache(),undefined);
assert.throws(() => m.enableCompileCache({directory:42}), {code:"ERR_INVALID_ARG_TYPE"});
assert.equal(m.enableCompileCache(__filename).status,status.FAILED);
const result = m.enableCompileCache({directory:"cache"});
assert.equal(result.status,status.ENABLED);
assert.equal(result.directory,require("node:path").resolve("cache"));
const path = m.getCompileCacheDir();
assert(path.startsWith(result.directory + require("node:path").sep));
assert.deepEqual(m.enableCompileCache("other"),{status:status.ALREADY_ENABLED,directory:path});
const f = require("./lib.cjs");
assert.equal(f.toString(),"function f() { return 42 }");
assert.equal(f(),42);
const count = () => fs.readdirSync(path).length;
console.log(count());
m.flushCompileCache();
m.flushCompileCache();
console.log(count());
"#).unwrap();
    fs::write(dir.path().join("lib.cjs"), "module.exports = function f() { return 42 }").unwrap();
    let launch = || {
        let out = crate::compat::trusted(Command::new(ibex_bin()))
            .current_dir(dir.path())
            .env_remove("NODE_COMPILE_CACHE")
            .env_remove("NODE_DISABLE_COMPILE_CACHE")
            .env("IBEX_GC_STRESS", "1")
            .arg("launcher.cjs")
            .output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(launch(), "0\n1\n");
    assert_eq!(launch(), "1\n1\n");
    let disabled = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .env("NODE_COMPILE_CACHE", "disabled")
        .env("NODE_DISABLE_COMPILE_CACHE", "0")
        .args(["-e", "const m=require('module');console.log(m.enableCompileCache().status, m.getCompileCacheDir())"])
        .output().unwrap();
    assert!(disabled.status.success(), "{disabled:?}");
    assert_eq!(disabled.stdout, b"3 undefined\n");
    assert!(!dir.path().join("disabled").exists());
}

// @ref LLP 0019.003#6-source-loader — when a project moves, only loader
// paths follow it. A user literal may equal a compiled filename.
#[test]
fn compile_cache_moves_and_revalidates_package_resolution() {
    let dir = TempDir::new("cache-move");
    let start = dir.path().join("start");
    let moved = dir.path().join("next 漢 % #");
    fs::create_dir_all(start.join("node_modules/pkg")).unwrap();
    let initial = start.canonicalize().unwrap().join("app.mjs");
    fs::write(start.join("app.mjs"), format!(r#"
import {{getCompileCacheDir}} from 'node:module';
import {{pathToFileURL}} from 'node:url';
import {{resolve,sep}} from 'node:path';
import assert from 'node:assert/strict';
import lib from 'pkg';
assert.equal(import.meta.url, pathToFileURL(resolve('app.mjs')).href);
assert.equal(import.meta.filename,resolve('app.mjs'));
assert.equal(lib.dir, resolve('node_modules/pkg'));
assert.equal({:?},process.argv[2]);
console.log(lib.value, getCompileCacheDir().startsWith(resolve('cache')+sep));
"#, initial.to_str().unwrap())).unwrap();
    let set_main = |base: &std::path::Path, file: &str| {
        fs::write(base.join("node_modules/pkg/package.json"),
            format!(r#"{{"name":"pkg","main":"{file}.cjs"}}"#)).unwrap();
    };
    set_main(&start, "a");
    for (file, n) in [("a", 1), ("b", 2)] {
        fs::write(start.join(format!("node_modules/pkg/{file}.cjs")),
            format!("module.exports = {{dir:__dirname,value:{n}}}")).unwrap();
    }
    let launch = |base: &std::path::Path, n: u8, hit: bool| {
        let out = crate::compat::trusted(Command::new(ibex_bin()))
            .current_dir(base)
            .env_remove("NODE_DISABLE_COMPILE_CACHE")
            .env("NODE_COMPILE_CACHE", "cache")
            .env("NODE_COMPILE_CACHE_PORTABLE", "1")
            .env("NODE_DEBUG_NATIVE", "COMPILE_CACHE")
            .arg("app.mjs").arg(&initial).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{n} true\n"));
        let debug = String::from_utf8_lossy(&out.stderr);
        assert_eq!(debug.contains("app.mjs was accepted"), hit, "{debug}");
        assert_eq!(debug.contains("writing cache for"), !hit, "{debug}");
    };
    launch(&start, 1, false);
    fs::rename(&start, &moved).unwrap();
    launch(&moved, 1, true);
    set_main(&moved, "b");
    launch(&moved, 2, false);
    let only = |path| fs::read_dir(path).unwrap().next().unwrap().unwrap().path();
    let cache = only(only(moved.join("cache")));
    fs::write(&cache, "truncated").unwrap();
    launch(&moved, 2, false);
    launch(&moved, 2, true);
}

// @ref LLP 0019.003#45-worker-threads — the worker environment, not
// the parent program, selects a cache for its entry file.
#[cfg(feature = "workers")]
#[test]
fn compile_cache_worker_environment_applies_to_its_first_file() {
    let dir = TempDir::new("cache-worker");
    fs::write(dir.path().join("worker.cjs"), r#"
const {Worker,isMainThread} = require("node:worker_threads");
const {getCompileCacheDir,flushCompileCache} = require("node:module");
if (isMainThread) {
  new Worker(__filename, {env:{NODE_COMPILE_CACHE:"worker-cache"}})
    .on("exit",code => console.log(code,getCompileCacheDir()));
} else {
  flushCompileCache();
  const path = getCompileCacheDir();
  console.log(path.startsWith(process.cwd()+"/worker-cache/"),require("node:fs").readdirSync(path).length);
}
"#).unwrap();
    let out = crate::compat::trusted(Command::new(ibex_bin())).current_dir(dir.path())
        .env_remove("NODE_COMPILE_CACHE")
        .arg("worker.cjs").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"true 1\n0 undefined\n");
}

// @ref LLP 0019.003#6-source-loader — compare the returned text, including
// semicolons that keep a following statement or class member independent.
#[test]
fn strip_types_preserves_positions_and_rejects_runtime_transforms() {
    let dir = TempDir::new("strip-source");
    fs::write(dir.path().join("check.mjs"), r#"
import assert from 'node:assert/strict';
import Module, {createRequire, stripTypeScriptTypes as strip} from 'node:module';
assert.equal(typeof strip,'function');
assert.equal(strip,createRequire(import.meta.url)('module').stripTypeScriptTypes);
assert.equal(strip,Module.stripTypeScriptTypes);
assert.equal(strip,(await import('node:module')).stripTypeScriptTypes);
const warnings = [];
process.on('warning', w => warnings.push([w.name,w.message]));
assert.equal(strip('const x: number = 1;', {mode:'strip',sourceUrl:'source.ts'}),
  'const x         = 1;\n\n//# sourceURL=source.ts');
assert.equal(strip('function f<T>(this: T, x?: T): T { return x! as T; }'),
  'function f   (         x    )    { return x      ; }');
assert.equal(strip('import { type Foo, foo } from "pkg";\nexport type {Foo};\nexport {foo};'),
  'import {           foo } from "pkg";\n                  \nexport {foo};');
assert.equal(strip('let x: "ñ€🦊" = "a";'), 'let x   \u00a0\u2002 \ufeff  = "a";');
assert.equal(strip('const f = (x: number):\n number => x + 1;'),
  'const f = (x          \n      ) => x + 1;');
assert.equal(strip('const a=1\ntype A = number;\n[2].map(x => x)'),
  'const a=1\n;               \n[2].map(x => x)');
assert.equal(strip('type A=1;\ntype B=2;\n(function(){})()'),
  '        ;\n         \n(function(){})()');
assert.equal(strip('class F { private async *items<T>(x:T) { yield x!; } }'),
  'class F { ;       async *items   (x  ) { yield x ; } }');
assert.equal(strip('export abstract class Foo<T> implements Bar { protected readonly x!: T; }'),
  'export          class Foo                   {                    x    ; }');
const plain = '// literal as T\nconst msg = "ok: type"; const pattern = /as T!/g;';
assert.equal(strip(plain),plain);
for (const args of [[false],['',null],['',[]],['',{sourceUrl:2}]])
  assert.throws(()=>strip(...args),{code:'ERR_INVALID_ARG_TYPE'});
for (const options of [{mode:'transform'},{sourceMap:true}])
  assert.throws(()=>strip('',options),{code:'ERR_INVALID_ARG_VALUE'});
for (const text of ['enum A { B }','class C {constructor(public x: number){}}',
    'namespace A { export const x = 1 }','import F = require("f");','export = 1;','const n = <T>x;'])
  assert.throws(()=>strip(text),{name:'SyntaxError',code:'ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX'});
assert.throws(()=>strip('const x: number = ;'),{name:'SyntaxError',code:'ERR_INVALID_TYPESCRIPT_SYNTAX'});
await new Promise(resolve=>setImmediate(resolve));
assert.deepEqual(warnings,[['ExperimentalWarning',
  'stripTypeScriptTypes is an experimental feature and might change at any time']]);
console.log('ok');
"#).unwrap();
    assert_eq!(run(&dir, &["--no-warnings", "check.mjs"], None), "ok\n");
    // The source host applies its own compiler limits before lowering.
    let depth = r#"
const {stripTypeScriptTypes: strip} = require('module');
require('assert').throws(() => strip('1' + '+1'.repeat(300)), {code:'ERR_INVALID_TYPESCRIPT_SYNTAX'});
console.log(strip('42'));
"#;
    assert_eq!(run(&dir, &["--no-warnings", "-e", depth], None), "42\n");
    let code = "require('module').stripTypeScriptTypes('let x: T=1;')";
    assert_eq!(run(&dir, &["--no-warnings", "-p", code], None), "let x   =1;\n");
}

#[test]
fn hook_can_strip_imports_when_automatic_typescript_is_disabled() {
    let dir = TempDir::new("hook-strip-disabled");
    fs::write(dir.path().join("items.ts"), r#"
export interface Item {value: number}
export function sum<T extends Item>(xs: T[]): number {
  return xs.reduce((s: number, item: T) => s + item.value, 0);
}
"#).unwrap();
    fs::write(dir.path().join("calc.ts"), r#"
import {sum, type Item} from './items.ts';
const items: Item[] = [{value:6},{value:36}] satisfies Item[];
export const answer = sum(items);
"#).unwrap();
    fs::write(dir.path().join("hook.mjs"), r#"
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks, stripTypeScriptTypes } from 'node:module';
assert.equal(process.features.typescript,false);
const loaded = [];
const reg = registerHooks({ load(url, context, next) {
  if (!url.endsWith('.ts')) return next(url,context);
  loaded.push(url);
  const source = stripTypeScriptTypes(readFileSync(new URL(url),'utf8'),{sourceUrl:url});
  return {format:'module',source,shortCircuit:true};
}});
const {answer} = await import('./calc.ts');
assert.equal(answer,42);
assert.equal(loaded.length,2);
reg.deregister();
console.log('ok');
"#).unwrap();
    assert_eq!(run(&dir, &["--no-warnings", "--no-strip-types", "hook.mjs"], None), "ok\n");
}

// @ref LLP 0019.003#6-source-loader — lexical declarations conflict with
// the parameters of a file wrapper, but commands run without that wrapper.
#[test]
fn commonjs_wrapper_scope_and_detection() {
    let dir = TempDir::new("wrapper-scope");
    let write = |file: &str, text: &str| fs::write(dir.path().join(file), text).unwrap();
    write("empty.mjs", "");
    let command = "let require, exports, module, __filename, __dirname; console.log(typeof this, typeof arguments)";
    assert_eq!(run(&dir, &["-e", command], None), "object undefined\n");
    assert_eq!(run(&dir, &[], Some(command)), "object undefined\n");
    assert_eq!(run(&dir, &["--import", "./empty.mjs", "-e", command], None), "object undefined\n");
    write("capture.js", r#"
"use strict";
const assert = require("node:assert/strict");
const top = arguments;
assert.equal(top.length,5);
assert(require("node:util").types.isArgumentsObject(top));
for (const [i, value] of [exports,require,module,__filename,__dirname].entries())
  assert.equal(top[i],value);
assert.equal(top[0],this);
assert.equal(eval("arguments"),top);
assert.equal((()=>eval("arguments"))(),top);
assert.equal((function(){return (()=>arguments[0])()})(42),42);
{ const module = true; assert(module); }
module.exports = {top, read:()=>()=>arguments};
"#);
    for (i, decl) in ["const {x:require} = {}", "let exports", "class module {}",
                      "let __filename", "const __dirname = 1"].iter().enumerate() {
        write(&format!("auto{i}.js"), &format!(r#"
{decl};
if (this !== undefined || typeof arguments !== 'undefined' || eval('typeof (arguments)') !== 'undefined')
  throw new Error('unexpected wrapper');
try {{ eval('arguments'); throw new Error('unexpected eval arguments'); }}
catch (e) {{ if (!(e instanceof ReferenceError)) throw e; }}
globalThis.count++;
"#));
    }
    write("main.cjs", r#"
const assert = require("node:assert/strict");
const first = require("./capture.js");
delete require.cache[require.resolve("./capture.js")];
const second = require("./capture.js");
assert.notEqual(first.top,second.top);
for (const copy of [first,second]) {
  assert.equal(copy.top,copy.read()());
  assert.equal(copy.top[2].exports,copy);
}
globalThis.count = 0;
for (let i=0;i<5;i++) require("./auto"+i+".js");
console.log(count);
"#);
    let out = crate::compat::trusted(Command::new(ibex_bin())).current_dir(dir.path()).arg("main.cjs")
        .env("IBEX_GC_STRESS", "1").output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"5\n");
}

// @ref LLP 0019.003#6-source-loader — catch errors at the ES module
// evaluation boundary and reuse the original exception across loaders.
#[test]
fn commonjs_wrapper_errors_cross_module_boundaries() {
    let dir = TempDir::new("wrapper-errors");
    let write = |file: &str, text: &str| fs::write(dir.path().join(file), text).unwrap();
    write("bad.js", "exports.x = 1; const require = () => {};");
    write("bad.cjs", "let require;");
    write("wait.mjs", "await 1;");
    write("parent.mjs", "import './wait.mjs'; require;");
    write("mixed.mjs", "await 1; __dirname;");
    write("inner.mjs", "try { exports; } catch (e) { globalThis.inner = e.message; }");
    fs::create_dir(dir.path().join("lib")).unwrap();
    write("lib/package.json", r#"{"type":"module"}"#);
    write("lib/mixed.js", "module.exports = 42;");
    write("main.cjs", r#"
const assert = require("node:assert/strict");
const load = name => require("./" + name);
assert.throws(()=>load("bad.cjs"), {name:"SyntaxError",message:"Identifier 'require' has already been declared"});
let first;
try { load("bad.js"); } catch (e) { first = e; }
assert(first instanceof ReferenceError);
assert.equal(first.message,"exports is not defined in ES module scope");
assert.throws(()=>load("bad.js"),e=>e === first);
(async()=>{
  await assert.rejects(import("./bad.js"),e=>e === first);
  await import("./inner.mjs");
  assert.equal(globalThis.inner,"exports is not defined");
  await assert.rejects(import("./parent.mjs"),{message:"require is not defined in ES module scope, you can use import instead"});
  await assert.rejects(import("./mixed.mjs"),{name:"ReferenceError",code:"ERR_AMBIGUOUS_MODULE_SYNTAX"});
  await assert.rejects(import("./lib/mixed.js?version=1"),/use the '\.cjs' file extension/);
  await assert.rejects(import("data:text/javascript,throw%2042"),e=>e===42);
  console.log("ok");
})().catch(e=>{console.error(e);process.exitCode=1});
"#);
    assert_eq!(run(&dir, &["main.cjs"], None), "ok\n");
}

// @ref LLP 0019.003#48-standalone-finalizers — a synchronous collection
// must retain both new and dereferenced objects through the job.
#[test]
fn explicit_gc_is_opt_in_and_keeps_targets_through_microtasks() {
    let dir = TempDir::new("gc_jobs");
    assert_eq!(run(&dir, &["-p", "typeof gc"], None), "undefined\n");
    assert_eq!(run(&dir, &["--expose_gc", "-p", "typeof gc"], None), "function\n");
    fs::write(dir.path().join("gc.env"), "NODE_OPTIONS=--expose-gc\n").unwrap();
    let env = "--env-file=gc.env";
    assert_eq!(run(&dir, &[env, "--no-expose-gc", "-p", "typeof gc"], None), "undefined\n");
    fs::write(dir.path().join("keep.cjs"), r#"
const assert = require("node:assert/strict");
const vm = require("node:vm");
const {PerformanceObserver,performance,constants} = require("node:perf_hooks");
const desc = Object.getOwnPropertyDescriptor(globalThis,"gc");
assert.deepEqual([gc.name,gc.length,desc.writable,desc.enumerable,desc.configurable],["gc",0,true,true,false]);
assert(Object.hasOwn(gc,"prototype"));
assert(process.allowedNodeEnvironmentFlags.has("--expose_gc"));
const keys = [];
gc(new Proxy({},{get(_,key) { keys.push(key); }}));
assert.deepEqual(keys,["type","execution","flavor"]);
assert.throws(() => gc({get execution() { throw new Error("read"); }}),/read/);
const entries = [];
const obs = new PerformanceObserver(list => entries.push(...list.getEntriesByType("gc")));
obs.observe({entryTypes:["gc"]});
const ref = new WeakRef({n:42}), later = new WeakRef({n:17});
assert.equal(gc({type:"minor"}),undefined);
gc();
assert.equal(ref.deref().n,42);
const sandbox = vm.createContext();
const run = code => vm.runInContext(code,sandbox);
run("globalThis.ref = new WeakRef({n:13})");
process.nextTick(() => { gc(); assert.equal(ref.deref().n,42); });
Promise.resolve().then(() => {
  gc();
  assert.equal(ref.deref().n,42);
  assert.equal(run("gc();ref.deref().n"),13);
});
setImmediate(async () => {
  assert.equal(later.deref().n,17);
  gc();
  assert.equal(ref.deref(),undefined);
  assert.equal(later.deref().n,17);
  assert.equal(run("gc();ref.deref()"),undefined);
  const p = gc({execution:"async"});
  assert(p instanceof Promise);
  assert.equal(await p,undefined);
  assert.equal(later.deref(),undefined);
  assert.equal(await run("gc({execution:'async'}).then(()=>42)"),42);
  assert(entries.some(e => e.detail.kind === constants.NODE_PERFORMANCE_GC_MAJOR &&
    e.detail.flags === constants.NODE_PERFORMANCE_GC_FLAGS_FORCED));
  assert(entries.some(e => e.detail.kind === constants.NODE_PERFORMANCE_GC_MINOR));
  assert.equal(performance.getEntriesByType("gc").length,0);
  obs.disconnect();
  console.log("ok");
});
"#).unwrap();
    assert_eq!(run(&dir, &[env, "keep.cjs"], None), "ok\n");
}

#[cfg(feature = "workers")]
#[test]
fn workers_inherit_the_process_gc_flag_even_with_empty_exec_argv() {
    let dir = TempDir::new("gc_threads");
    fs::write(dir.path().join("workers.cjs"), r#"
const assert = require("node:assert/strict");
const {Worker} = require("node:worker_threads");
const code = "gc();require('node:worker_threads').parentPort.postMessage(typeof gc)";
globalThis.gc = undefined;
process.execArgv.length = 0;
assert.throws(() => new Worker(code,{eval:true,execArgv:["--expose-gc"]}),{code:"ERR_WORKER_INVALID_EXEC_ARGV"});
new Worker(code,{eval:true,execArgv:[]}).on("message",type => {
  assert.equal(type,"function");
  console.log("inherited");
});
"#).unwrap();
    assert_eq!(run(&dir, &["--expose-gc", "workers.cjs"], None), "inherited\n");
}

// @ref LLP 0019.003#6-source-loader — Pi imports one untyped dependency
// along multiple paths. Both paths must share its single evaluation.
#[test]
fn repeated_imports_share_syntax_detected_modules() {
    let dir = TempDir::new("shared_untyped");
    for (file, body) in [
        ("c.js", "module.exports = {}"),
        ("e.js", "export default {}"),
        ("left.mjs", "import c from './c.js'; import e from './e.js'; export {c,e}"),
        ("right.mjs", "import c from './c.js'; import e from './e.js'; export {c,e}"),
        ("main.mjs", "import * as a from './left.mjs'; import * as b from './right.mjs';
            console.log(a.c === b.c, a.e === b.e, a.c !== a.e)"),
    ] {
        fs::write(dir.path().join(file), body).unwrap();
    }
    assert_eq!(super::run_node_fixture(&dir, "main.mjs", &[]), "true true true\n");
}

// @ref LLP 0019.003#6-source-loader — long generated literal tables need no recursive evaluation.
#[test]
fn generated_string_table_keeps_source_and_depth_bounds() {
    let dir = TempDir::new("literal-chain");
    let words = "'a\\n' + ".repeat(550);
    fs::write(
        dir.path().join("table.cjs"),
        format!("function text() {{ return {words}'tail'; }}\nmodule.exports = text;"),
    ).unwrap();
    fs::write(dir.path().join("main.cjs"), r#"
const text = require('./table.cjs');
console.log(text() === 'a\n'.repeat(550) + 'tail', text.toString().includes("'a\\n' + "));
"#).unwrap();
    assert_eq!(run(&dir, &["main.cjs"], None), "true true\n");
    fs::write(dir.path().join("deep.cjs"), format!("let x=1; {}x;", "x + ".repeat(550))).unwrap();
    let bad = crate::compat::trusted(Command::new(ibex_bin())).current_dir(dir.path())
        .arg("deep.cjs").output().unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("max_ast_depth"));
}
