use super::{Command, TempDir, ibex_bin, run_node_fixture};
use std::fs;

// @ref LLP 0019.003#6-source-loader — apply the trusted file cap to both graph paths.
#[test]
fn node_large_bundled_dependency_loads_statically_and_at_runtime() {
    let dir = TempDir::new("large_node_module");
    let padding = " ".repeat(4 * 1024 * 1024);
    for file in ["a.cjs", "b.cjs"] {
        std::fs::write(
            dir.path().join(file),
            format!("/*{padding}*/module.exports = 21;"),
        )
        .unwrap();
    }
    std::fs::write(
        dir.path().join("main.cjs"),
        "console.log(require('./a.cjs') + require(process.argv[2]));",
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "main.cjs", &["./b.cjs"]), "42\n");
}

// @ref LLP 0019.003#6-source-loader — startup modules use the app's live records.
fn run(dir: &TempDir, args: &[&str], code: i32) -> String {
    let out = Command::new(ibex_bin())
        .current_dir(dir.path())
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    if code == 0 {
        assert!(out.stderr.is_empty(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    } else {
        assert!(out.stdout.is_empty(), "{out:?}");
        String::from_utf8(out.stderr).unwrap()
    }
}

#[test]
fn preloads_share_the_entry_graph_and_preserve_argument_order() {
    let dir = TempDir::new("preload");
    let base = dir.path();
    fs::create_dir(base.join("app")).unwrap();
    fs::create_dir_all(base.join("node_modules/setup")).unwrap();
    fs::write(
        base.join("node_modules/setup/index.js"),
        "seq.push('second');",
    )
    .unwrap();
    fs::write(
        base.join("shared.cjs"),
        "seq.push('shared');module.exports={};",
    )
    .unwrap();
    fs::write(
        base.join("setup.cjs"),
        r#"
globalThis.seq = [module.parent.id, module.isPreloading, require.main === undefined];
globalThis.value = require('./shared.cjs');
process.nextTick(() => seq.push(module.isPreloading, 'tick'));
Promise.resolve().then(() => seq.push('promise'));
"#,
    )
    .unwrap();
    fs::write(
        base.join("wait.mjs"),
        r#"
import shared from './shared.cjs';
seq.push(import.meta.main, shared === value);
await new Promise(r => setTimeout(r, 2));
seq.push('ready');
"#,
    )
    .unwrap();
    fs::write(base.join("last.mjs"), "seq.push('last');").unwrap();
    fs::write(
        base.join("app/main.mjs"),
        r#"
import '../wait.mjs';
import shared from '../shared.cjs';
console.log(seq.join(','), import.meta.main, shared === value);
console.log(process.execArgv.join(' '));
console.log(process.argv.slice(2).join(' '));
"#,
    )
    .unwrap();
    fs::write(
        base.join("app/main.cjs"),
        r#"
console.log(seq.join(','), require.main === module, require('../shared.cjs') === value, module.id);
"#,
    )
    .unwrap();
    let flags = [
        "--import=./wait.mjs",
        "-r",
        "./setup.cjs",
        "--require=setup",
        "--import",
        "./last.mjs",
        "--require",
        "./setup.cjs",
    ];
    let args = [&flags[..], &["app/main.mjs", "-r", "argument"]].concat();
    let prefix = "internal/preload,true,true,shared,second";
    assert_eq!(
        run(&dir, &args, 0),
        format!(
            "{prefix},false,tick,promise,false,true,ready,last true true\n{}\n-r argument\n",
            flags.join(" ")
        )
    );
    assert_eq!(
        run(
            &dir,
            &[
                "run",
                "-r",
                "./setup.cjs",
                "--require=setup",
                "app/main.cjs"
            ],
            0
        ),
        format!("{prefix} true true .\n")
    );
}

#[test]
fn preload_failure_does_not_start_the_entry() {
    let dir = TempDir::new("bad-preload");
    fs::write(dir.path().join("main.cjs"), "console.log('ran');").unwrap();
    fs::write(
        dir.path().join("bad.mjs"),
        "await new Promise(r=>setTimeout(r, 2)); throw new Error('startup failed');",
    )
    .unwrap();
    fs::write(
        dir.path().join("bad.cjs"),
        "throw new Error('failed early');",
    )
    .unwrap();
    for (option, name, expected) in [
        ("--require", "./bad.cjs", "failed early"),
        ("--import", "./bad.mjs", "startup failed"),
        ("-r", "./missing.cjs", "internal/preload"),
        ("--import", "./missing.mjs", "missing.mjs"),
    ] {
        let err = run(&dir, &[option, name, "main.cjs"], 1);
        assert!(err.contains(expected), "{err}");
    }
    for flag in ["-r", "--import", "--require=", "--import="] {
        assert!(run(&dir, &[flag], 2).contains("module specifier"));
    }
    assert!(run(&dir, &["-r", "./bad.cjs", "-p", "42"], 2).contains("native source file"));
}

#[cfg(feature = "workers")]
#[test]
fn file_workers_inherit_preloads_unless_overridden() {
    let dir = TempDir::new("worker-preload");
    fs::write(
        dir.path().join("setup.cjs"),
        "globalThis.order=[module.isPreloading,require('worker_threads').isMainThread];",
    )
    .unwrap();
    fs::write(
        dir.path().join("wait.mjs"),
        "await new Promise(r=>setTimeout(r, 2)); order.push('imported');",
    )
    .unwrap();
    fs::write(
        dir.path().join("worker.cjs"),
        r#"
const {isMainThread, parentPort, Worker} = require('worker_threads');
if (!isMainThread) parentPort.postMessage([globalThis.order || [], process.execArgv]);
else {
  const run = execArgv => new Promise((resolve, reject) => new Worker(__filename, {execArgv})
    .once('message', resolve).once('error', reject));
  (async () => {
    process.execArgv.length = 0;
    console.log(JSON.stringify(await run()));
    console.log(JSON.stringify(await run([])));
    console.log(JSON.stringify(await run(['--import=./wait.mjs', '-r', './setup.cjs'])));
    try { new Worker(__filename, {execArgv: ['-r']}); } catch (e) { console.log(e.code); }
  })();
}
"#,
    )
    .unwrap();
    assert_eq!(
        run(&dir, &["-r", "./setup.cjs", "worker.cjs"], 0),
        r#"[[true,false],["-r","./setup.cjs"]]
[[],[]]
[[true,false,"imported"],["--import=./wait.mjs","-r","./setup.cjs"]]
ERR_WORKER_INVALID_EXEC_ARGV
"#
    );
}

#[test]
fn require_esm_checks_transitive_await_before_any_evaluation() {
    let dir = TempDir::new("require_esm");
    let root = dir.path();
    for (name, body) in [
        ("sync.mjs", "export const value=42; export default value;"),
        ("custom.mjs", "const n=7; export {n as 'module.exports'};"),
        (
            "wait.mjs",
            "globalThis.ran=true; await 0; export const ready=true;",
        ),
        ("graph.mjs", "import './wait.mjs'; export const result=1;"),
    ] {
        fs::write(root.join(name), body).unwrap();
    }
    fs::write(
        root.join("main.cjs"),
        r#"
const ns = require('./sync.mjs');
console.log(ns === require(process.argv[2]), ns.default, ns.value, ns.__esModule);
console.log(require('./custom.mjs'));
function check(fn) {
  try {fn();} catch(e) {
    if (e.requireStack[0] !== __filename || Object.keys(e).includes("requireStack")) throw e;
    console.log(e.code, !!globalThis.ran);
  }
}
check(() => require('./wait.mjs'));
check(() => require(process.argv[3]));
Promise.all([import('./sync.mjs'), import(process.argv[3])]).then(([esm,graph]) => {
  console.log(ns === esm, esm.default, esm.__esModule, graph.result);
  check(() => require(process.argv[3]));
});
"#,
    )
    .unwrap();
    assert_eq!(
        run(
            &dir,
            &["-r", "./sync.mjs", "main.cjs", "./sync.mjs", "./graph.mjs"],
            0
        ),
        concat!(
            "true 42 42 true\n7\n",
            "ERR_REQUIRE_ASYNC_MODULE false\nERR_REQUIRE_ASYNC_MODULE false\n",
            "false 42 undefined 1\nERR_REQUIRE_ASYNC_MODULE true\n"
        )
    );
    let err = run(&dir, &["-r", "./graph.mjs", "main.cjs"], 1);
    assert!(err.contains("top-level await"), "{err}");
}

#[test]
fn module_sync_exports_agree_across_resolution_modes() {
    let dir = TempDir::new("module_sync");
    let package = dir.path().join("node_modules/conditional");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"exports":{"module-sync":"./sync.mjs","import":"./i.js","require":"./r.js"}}"#,
    )
    .unwrap();
    fs::write(package.join("sync.mjs"), "export default 'sync';").unwrap();
    fs::write(package.join("i.js"), "module.exports='import';").unwrap();
    fs::write(package.join("r.js"), "module.exports='require';").unwrap();
    fs::write(
        dir.path().join("main.cjs"),
        r#"
const spec = process.argv[2];
const a = require('conditional');
console.log(process.features.require_module, a.default, a === require(spec));
console.log(require.resolve(spec).endsWith('/sync.mjs'));
Promise.all([import(spec), import('conditional')]).then(([b,c]) => console.log(b.default, b === c));
"#,
    )
    .unwrap();
    assert_eq!(
        run(&dir, &["main.cjs", "conditional"], 0),
        "true sync true\ntrue\nsync true\n"
    );
}
