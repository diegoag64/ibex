//! @ref LLP 0019.003#6-source-loader — commands share the launch directory's
//! module records with preloads. Only the parent evaluates the command text.
use super::{Command, TempDir, ibex_bin};
use std::{fs, io::Write, process::Stdio};

fn run(dir: &TempDir, args: &[&str], input: Option<&str>) -> String {
    let mut child = Command::new(ibex_bin())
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
        let out = Command::new(ibex_bin()).args(args).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(message),
            "{out:?}"
        );
    }
}
