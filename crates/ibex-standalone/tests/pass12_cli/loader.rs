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
        "const a = require('./a.cjs'); const b = require('./b.cjs');
         console.log(a + b, b === require(process.argv[2]));",
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "main.cjs", &["./b.cjs"]), "42 true\n");
}

// @ref LLP 0019.003#6-source-loader — overflow the aggregate function
// table without overflowing an individual file or the input byte budget.
#[test]
fn source_graph_splits_preserve_identity_cycles_and_the_outer_checkpoint() {
    let dir = TempDir::new("split_source");
    let root = dir.path();
    fs::write(root.join("index.cjs"), r#"
globalThis.order = ["entry"];
process.nextTick(() => order.push("tick"));
exports.x = 39;
const a = require("./a.cjs");
const b = require("./b.cjs");
const c = require("./c.cjs");
const d = require("./d.cjs");
if (a.b !== b || b.c !== c || c.d !== d || d.parent !== module) throw Error("cycle");
if (require(process.argv[2]) !== d) throw Error("duplicate");
order.push("done");
import("./read.mjs").then(({v}) => console.log(v, order.join(",")));
"#).unwrap();
    let functions = "void (() => 1);\n".repeat(16_400);
    for (name, tail) in [
        ("a", "exports.b = require('./b.cjs');"),
        ("b", "exports.c = require('./c.cjs');"),
        ("c", "exports.d = require('./d.cjs');"),
        ("d", "exports.parent = module.parent.parent.parent.parent; exports.x = require('./index.cjs').x;"),
    ] {
        fs::write(root.join(format!("{name}.cjs")),
            format!("order.push('{name}');\n{functions}{tail}")).unwrap();
    }
    fs::write(root.join("read.mjs"),
        "import d from './d.cjs'; import {n} from './shared.mjs'; export const v = d.x + n;").unwrap();
    fs::write(root.join("shared.mjs"), "order.push('shared'); export const n = 3;").unwrap();
    assert_eq!(run_node_fixture(&dir, "index.cjs", &["./d.cjs"]),
        "42 entry,a,b,c,d,done,tick,shared\n");
}

// @ref LLP 0019.003#6-source-loader — optional files can fail at the
// call site. Static imports and closed builds still have to link up front.
#[test]
fn only_live_lazy_edges_can_defer_a_compile_failure() {
    let dir = TempDir::new("lazy_compile_failure");
    let root = dir.path();
    fs::write(root.join("bad.cjs"), "module.exports = ;").unwrap();
    fs::write(root.join("bad.mjs"), "export const x = ;").unwrap();
    let source = r#"
console.log("once");
if (process.argv[2]) require("./bad.cjs");
try { require("./bad.cjs"); } catch (e) { console.log("require", e.name); }
import("./bad.mjs").catch(e => console.log("import", e.name));
console.log("done");
"#;
    fs::write(root.join("index.cjs"), source).unwrap();
    let expected = "once\nrequire SyntaxError\ndone\nimport SyntaxError\n";
    assert_eq!(run_node_fixture(&dir, "index.cjs", &[]), expected);
    assert_eq!(run(&dir, &["-e", source], 0), expected);
    fs::write(root.join("static.mjs"), "import './bad.mjs'; console.log('ran');").unwrap();
    for args in [
        &["run", "--bundler", "native", "static.mjs"][..],
        &["build", "--bundler", "native", "index.cjs", "-o", "closed"],
    ] {
        assert!(run(&dir, args, 7).contains("bad."));
    }
    assert!(!root.join("closed").exists());
}

// @ref LLP 0019.003#6-source-loader — Next passes half the system RAM to
// its child. Keep Node's precedence and expose the actual VM limit.
#[test]
fn source_heap_budget_is_set_before_preloads() {
    let dir = TempDir::new("heap_options");
    fs::write(dir.path().join("defaults.env"), "NODE_OPTIONS=--max_old_space_size=96").unwrap();
    fs::write(dir.path().join("pre.cjs"),
        "globalThis.limit = require('v8').getHeapStatistics().heap_size_limit / 1048576;").unwrap();
    fs::write(dir.path().join("entry.cjs"), "console.log(limit, process.execArgv.join(' '))").unwrap();
    let invoke = |env: Option<&str>, flags: &[&str]| {
        let mut cmd = crate::compat::trusted(Command::new(ibex_bin()));
        cmd.current_dir(dir.path()).env_remove("NODE_OPTIONS");
        if let Some(value) = env { cmd.env("NODE_OPTIONS", value); }
        let out = cmd.args(flags).args(["-r", "./pre.cjs", "entry.cjs"]).output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(invoke(None, &[]), "256 -r ./pre.cjs\n");
    assert_eq!(invoke(None, &["--env-file=defaults.env"]), "96 --env-file=defaults.env -r ./pre.cjs\n");
    assert_eq!(invoke(Some("--max-old-space-size=32768"), &[]), "2045 -r ./pre.cjs\n");
    assert_eq!(invoke(Some("--max-old-space-size=128"), &["--max_old_space_size=384"]),
        "384 --max_old_space_size=384 -r ./pre.cjs\n");
    assert!(run(&dir, &["--max-old-space-size=bad", "entry.cjs"], 9).contains("bad option"));
}

// @ref LLP 0019.003#6-source-loader — defaults precede all preloads.
#[test]
fn environment_flags_preserve_precedence_and_explicit_arguments() {
    let dir = TempDir::new("env_flags");
    let root = dir.path();
    fs::write(root.join("base.env"),
        "IBEX_LAYER=base\nIBEX_SHELL=base\nNODE_OPTIONS=--require=\"./set up.cjs\" --enable-source-maps").unwrap();
    fs::write(root.join("last.env"),"IBEX_LAYER=last\nIBEX_SHELL=last").unwrap();
    fs::write(root.join("set up.cjs"),"globalThis.order = [process.env.IBEX_LAYER]").unwrap();
    fs::write(root.join("pre.mjs"),"order.push(process.env.IBEX_SHELL)").unwrap();
    fs::write(root.join("main.mjs"),r#"
import assert from 'node:assert/strict';
assert.deepEqual(order,['last','shell']);
assert.equal(process.sourceMapsEnabled,false);
assert.deepEqual(process.execArgv,['--import','./pre.mjs','--env-file','base.env',
  '--env-file=last.env','--no-enable-source-maps']);
assert.equal(process.argv[2],'--env-file=ignored');
console.log('ok');
"#).unwrap();
    let output = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(root)
        .env_remove("NODE_OPTIONS")
        .env_remove("IBEX_LAYER")
        .env("IBEX_SHELL", "shell")
        .args(["--import", "./pre.mjs", "--env-file", "base.env", "--env-file=last.env",
            "--no-enable-source-maps", "main.mjs", "--env-file=ignored"])
        .output().unwrap();
    assert!(output.status.success() && output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout, b"ok\n");
    assert!(run(&dir, &["--env-file=absent", "-p", "42"], 9).contains("absent"));
    let optional = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(root)
        .args(["--env-file-if-exists=absent", "-p", "42"])
        .output().unwrap();
    assert_eq!(optional.status.code(), Some(0));
    assert_eq!(optional.stdout, b"42\n");
    assert!(String::from_utf8_lossy(&optional.stderr).contains("absent"));
    let bad = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(root)
        .env("NODE_OPTIONS", "--env-file=last.env")
        .args(["-p", "42"]).output().unwrap();
    assert_eq!(bad.status.code(), Some(9));
    assert!(bad.stdout.is_empty());
}

// @ref LLP 0019.003#45-worker-threads — the startup file can change
// or disappear before the worker starts.
#[cfg(feature = "workers")]
#[test]
fn workers_inherit_environment_file_values_without_reopening() {
    let dir = TempDir::new("worker_env_files");
    fs::write(dir.path().join("settings.env"), "IBEX_FILE_VALUE=original").unwrap();
    fs::write(dir.path().join("parent.cjs"),r#"
const {Worker} = require('node:worker_threads');
require('node:fs').unlinkSync('settings.env');
const code = "require('node:worker_threads').parentPort.postMessage(process.env.IBEX_FILE_VALUE || 'empty')";
const value = opts => new Promise((resolve,reject) =>
  new Worker(code,{eval:true,env:{},...opts}).once('message',resolve).once('error',reject));
Promise.all([value({}),value({execArgv:[]}),value({env:{IBEX_FILE_VALUE:'explicit'}})])
  .then(values=>console.log(values.join(' ')));
"#).unwrap();
    assert_eq!(run(&dir, &["--env-file=settings.env", "parent.cjs"], 0), "original empty explicit\n");
}

// @ref LLP 0019.003#6-source-loader — startup modules use the app's live records.
fn run(dir: &TempDir, args: &[&str], code: i32) -> String {
    let out = crate::compat::trusted(Command::new(ibex_bin()))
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

// @ref LLP 0019.003#31-paths — compiled URLs and runtime URL conversion must agree.
#[test]
fn late_module_file_url_and_directory_entry_agree() {
    let dir = TempDir::new("url_identity");
    std::fs::write(dir.path().join("pkg ~ #%[ü].mjs"),
        "export const url = import.meta.url, file = import.meta.filename;").unwrap();
    std::fs::write(dir.path().join("entry.mjs"), r#"
import assert from "node:assert/strict";
import {readdirSync,readFileSync} from "node:fs";
import {pathToFileURL,fileURLToPath} from "node:url";
import {resolve} from "node:path";
const name = readdirSync(".").find(x=>x.startsWith("pkg"));
const target = pathToFileURL(resolve(name));
assert.match(target.href,/pkg%20%7E%20%23%25%5B/);
assert.ok(readFileSync(target,"utf8").startsWith("export"));
const lib = await import(target);
assert.equal(lib.url,target.href);
assert.equal(lib.file,fileURLToPath(target));
assert.equal(await import(target.href),lib);
console.log("ok");
"#).unwrap();
    assert_eq!(run(&dir, &["entry.mjs"], 0), "ok\n");
}

// @ref LLP 0019.003#6-source-loader — execute package CLIs, including side-effect imports.
#[test]
fn package_cli_uses_conditions_for_preloads_static_and_late_edges() {
    let dir = TempDir::new("package_conditions");
    let root = dir.path();
    let pkg = root.join("node_modules/pkg");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(root.join("package.json"), r#"{"type":"module","sideEffects":false}"#).unwrap();
    fs::write(root.join("start.mjs"), "import './run.mjs'").unwrap();
    fs::write(root.join("pre.cjs"), "globalThis.before = require('pkg')").unwrap();
    fs::write(pkg.join("package.json"), r#"{"exports":{
        ".":{"flavor":"./one.cjs","default":"./plain.cjs"},
        "./alternate":{"second":"./two.cjs","default":"./plain.cjs"}
    }}"#).unwrap();
    for name in ["plain", "one", "two"] {
        fs::write(pkg.join(format!("{name}.cjs")), format!("module.exports = '{name}'")).unwrap();
    }
    fs::write(root.join("run.mjs"), r#"
import value from 'pkg';
import {createRequire} from 'node:module';
const req = createRequire(import.meta.url);
const name = process.argv[2];
const late = await import(name);
console.log(globalThis.before ?? '-', value, req(name), late.default,
            req.resolve(name).endsWith(late.default + '.cjs'), JSON.stringify(process.execArgv));
"#).unwrap();
    let entry = ["start.mjs", "pkg/alternate"];
    assert_eq!(run(&dir, &entry, 0), "- plain plain plain true []\n");
    let flags = ["-r", "./pre.cjs", "--conditions=flavor", "-C", "second"];
    assert_eq!(
        run(&dir, &[&flags[..], &entry[..]].concat(), 0),
        "one one two two true [\"-r\",\"./pre.cjs\",\"--conditions=flavor\",\"-C\",\"second\"]\n"
    );
    fs::write(root.join("hook.cjs"), r#"
require('node:module').registerHooks({
  resolve(name, context, next) {
    if (name !== 'pkg') return next(name, context);
    console.log(context.conditions.includes('flavor'));
    return next(name, { ...context, conditions: [] });
  }
});
console.log(require('pkg'));
"#).unwrap();
    assert_eq!(run(&dir, &["--conditions", "flavor", "hook.cjs"], 0), "true\nplain\n");
    assert!(run(&dir, &["--conditions="], 2).contains("requires a condition"));

    #[cfg(unix)]
    {
        fs::write(root.join("fork.cjs"), r#"
const {serialize, deserialize} = require('node:v8');
if (process.send) {
  process.send(serialize({value: require('pkg')}));
  process.disconnect();
} else {
  require('node:child_process').fork(__filename).once('message', packet => {
    console.log(packet.type, deserialize(Buffer.from(packet)).value);
  });
}
"#).unwrap();
        assert_eq!(run(&dir, &["-C", "flavor", "fork.cjs"], 0), "Buffer one\n");
    }

    #[cfg(feature = "workers")]
    {
        fs::write(root.join("worker.cjs"), r#"
const {Worker, parentPort} = require('node:worker_threads');
if (parentPort) parentPort.postMessage(require('pkg'));
else {
  const start = execArgv => new Promise((resolve, reject) => new Worker(__filename, {execArgv})
    .once('message', resolve).once('error', reject));
  Promise.all([start(), start([])]).then(values => console.log(values.join(',')));
}
"#).unwrap();
        assert_eq!(run(&dir, &["-C", "flavor", "worker.cjs"], 0), "one,plain\n");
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
    assert!(run(&dir, &["-r", "./bad.cjs", "-p", "42"], 1).contains("failed early"));
    assert!(run(&dir, &["--import=./bad.mjs", "-e", "console.log(42)"], 1).contains("startup failed"));
}

// @ref LLP 0019.003#45-worker-threads — the entry and its ports, streams
// and failures belong to one worker and finish before the parent exits.
#[cfg(feature = "workers")]
#[test]
fn inline_worker_entries_share_the_source_loader() {
    let dir = TempDir::new("inline-worker-entries");
    fs::write(
        dir.path().join("preload.cjs"),
        r#"
globalThis.order = ['preloaded']; console.log("boot");
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("lib.cjs"),
        r#"
module.exports = n => n * 3;
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("main.cjs"),
        r#"
const {Worker, MessageChannel} = require('node:worker_threads');
const assert = require('node:assert/strict');
setTimeout(() => process.exit(91), 10000).unref();
function launch(program, options) {
  return new Promise((resolve, reject) => {
    const worker = new Worker(program, {...options, stdout:true});
    let output = '', message;
    worker.stdout.on('data', data => output += data);
    worker.on('message', value => message = value);
    worker.once('error', reject);
    worker.once('exit', code => {
      assert.equal(code, 0);
      resolve([message, output.trim()]);
    });
  });
}
(async () => {
  const {port1,port2} = new MessageChannel();
  const reply = new Promise(resolve => port1.once('message', resolve));
  const cjs = await launch(`
    const {workerData,parentPort} = require('node:worker_threads');
    const {port,n} = workerData;
    port.postMessage(require('./lib.cjs')(n));
    console.log(order[0]);
    parentPort.postMessage([process.argv.slice(1),module.id,require.main === undefined,process.env.N]);
  `,{eval:true,execArgv:['-r','./preload.cjs'], argv:['input'], env:{N:7},
     workerData:{port:port2,n:14},transferList:[port2]});
  assert.deepEqual(cjs,[[['[worker eval]','input'],'[worker eval]',true,'7'],'boot\npreloaded']);
  assert.equal(await reply,42);
  const esm = await launch(`
    import {parentPort} from 'node:worker_threads';
    import triple from './lib.cjs';
    parentPort.postMessage([triple(await Promise.resolve(3)),typeof require,import.meta.main]);
  `,{eval:true});
  assert.deepEqual(esm,[[9,'undefined',false],'']);
  const source = "import {parentPort} from 'node:worker_threads';" +
    "parentPort.postMessage([import.meta.url,import.meta.main,process.argv.slice(1)]);";
  const url = new URL('data:application/javascript,' + encodeURIComponent(source));
  assert.deepEqual(await launch(url,{argv:['data']}),[[url.href,true,['data']],'']);
  console.log('workers ok');
})();
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["main.cjs"], 0), "workers ok\n");
}

#[cfg(feature = "workers")]
#[test]
fn worker_streams_flush_binary_ranges_before_exit() {
    let dir = TempDir::new("worker-streams-flush");
    fs::write(
        dir.path().join("main.cjs"),
        r#"
const {Worker} = require('node:worker_threads');
const assert = require('node:assert/strict');
setTimeout(() => process.exit(91), 10000).unref();
const worker = new Worker(`
  process.stdin.pipe(process.stdout);
  process.stderr.write('start');
  process.on('exit', () => { process.stderr.write('!'); });
`,{eval:true,stdin:true,stdout:true,stderr:true});
let diagnostics = '';
const chunks = [];
worker.stderr.setEncoding('utf8');
worker.stderr.on('data', chunk => diagnostics += chunk);
worker.stdout.on('data', chunk => chunks.push(chunk));
const input = [];
for (let i = 0; i < 16; i++) {
  const slab = Buffer.alloc(65540, i);
  slab[0] = slab[65539] = 99;
  const view = slab.subarray(2,65538);
  input.push(view);
  worker.stdin.write(view);
}
worker.stdin.end();
worker.on('exit', code => {
  assert.equal(code,0);
  const data = Buffer.concat(chunks);
  assert.equal(data.compare(Buffer.concat(input)),0);
  assert.equal(data.compare(new Uint8Array([5,1,1]),1,3,65536,65538),0);
  assert.throws(() => data.compare(data,0,data.length+1),{code:'ERR_OUT_OF_RANGE'});
  assert.equal(diagnostics,'start!');
  console.log(data.length);
});
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["main.cjs"], 0), "1048576\n");
}

#[cfg(feature = "workers")]
#[test]
fn worker_errors_and_unsettled_module_completion() {
    let dir = TempDir::new("worker-errors-and");
    fs::write(
        dir.path().join("main.cjs"),
        r#"
const {Worker} = require('node:worker_threads');
const assert = require('node:assert/strict');
setTimeout(() => process.exit(91), 10000).unref();
function run(program) {
  return new Promise(resolve => {
    const worker = new Worker(program, {eval:typeof program === 'string'});
    const errors = [];
    worker.on('error', value => errors.push(value));
    worker.on('exit', code => resolve([code,errors]));
  });
}
(async () => {
  assert.deepEqual(await run('throw undefined'),[1,[undefined]]);
  assert.deepEqual(await run('throw 42n'),[1,[42n]]);
  const [code,errors] = await run('const = ;');
  assert.equal(code,1);
  assert(errors[0] instanceof SyntaxError);
  const pending = new URL('data:text/javascript,await new Promise(()=>{})');
  assert.deepEqual(await run(pending),[13,[]]);
  assert.deepEqual(await run('await new Promise(r => setTimeout(r,1))'),[0,[]]);
  console.log('errors ok');
})();
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["main.cjs"], 0), "errors ok\n");
}

#[cfg(feature = "workers")]
#[test]
fn worker_ports_preserve_transfer_order_and_pending_messages() {
    let dir = TempDir::new("worker-ports-preserve");
    fs::write(
        dir.path().join("main.cjs"),
        r#"
const {MessageChannel} = require('node:worker_threads');
const assert = require('node:assert/strict');
const {port1:sender,port2:receiver} = new MessageChannel();
const Original = globalThis.MessageEvent;
globalThis.MessageEvent = class { constructor() { throw Error("mock event"); } };
const a = new MessageChannel(), b = new MessageChannel();
let count = 0;
receiver.onmessage = event => {
  if (Original) assert.ok(event instanceof Original);
  assert.equal(event.target,receiver);
  if (++count === 1) {
    assert.equal(event.ports.length,2);
    assert.equal(event.ports[1],event.data);
    event.ports[0].postMessage('hello');
  } else {
    assert.equal(event.data,42);
    assert.deepEqual(event.ports,[]);
  }
  receiver.close();
};
a.port1.onmessage = event => {
  console.log(event.data);
  a.port1.close();
  b.port1.close();
};
sender.postMessage(b.port2,{transfer:[a.port2,b.port2]});
sender.postMessage(42);
process.on('exit', () => assert.equal(count,2));
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["main.cjs"], 0), "hello\n");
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

// @ref LLP 0019.003#6-source-loader — the last flag selects both
// package conditions and whether require may start an ES module.
#[test]
fn require_module_flags_apply_before_package_resolution() {
    let dir = TempDir::new("module_flags");
    let root = dir.path();
    fs::create_dir_all(root.join("node_modules/conditional")).unwrap();
    for (file, source) in [
        (
            "node_modules/conditional/package.json",
            "{\"exports\":{\"module-sync\":\"./sync.mjs\",\"require\":\"./r.cjs\",\"import\":\"./i.cjs\"}}",
        ),
        (
            "node_modules/conditional/sync.mjs",
            "export const value='sync'",
        ),
        (
            "node_modules/conditional/r.cjs",
            "module.exports={value:'require'}",
        ),
        (
            "node_modules/conditional/i.cjs",
            "module.exports={value:'import'}",
        ),
        (
            "file.mjs",
            "globalThis.ran=(globalThis.ran??0)+1;export const value=23;",
        ),
    ] {
        fs::write(root.join(file), source).unwrap();
    }
    fs::write(
        root.join("sync.cjs"),
        r#"const assert=require('node:assert/strict');
const {registerHooks}=require('node:module');
const enabled=process.features.require_module;
const resolved=require('node:path').resolve('node_modules/conditional',enabled?'sync.mjs':'r.cjs');
const expected=enabled ? 'sync' : 'require';
const spec=process.argv[2];
const first=require('conditional');
assert.equal(first.value,expected);
assert.equal(require(spec),first);
const keys=[];
const reg=registerHooks({resolve(name,ctx,next) {
  keys.push(ctx.conditions.includes('module-sync'));
  return next(name,ctx);
}});
assert.equal(require.resolve(spec),resolved);
if (enabled) assert.equal(require('./file.mjs').value,23);
else {
  assert.throws(()=>require('./file.mjs'),{code:'ERR_REQUIRE_ESM'});
  assert.equal(globalThis.ran,undefined);
}
Promise.all([import(spec),import('./file.mjs')]).then(([mod, file])=>{
  assert.equal((mod.default??mod).value,enabled?'sync':'import');
  assert.equal(file.value,23);
  assert(keys.length>=2 && keys.every(x=>x===enabled));
  reg.deregister();
  console.log(enabled,first.value,globalThis.ran);
});"#,
    )
    .unwrap();
    assert_eq!(
        run(&dir, &["--no-require-module", "sync.cjs", "conditional"], 0),
        "false require 1\n"
    );
    assert_eq!(
        run(
            &dir,
            &[
                "--no-experimental-require-module",
                "--experimental-require-module",
                "sync.cjs",
                "conditional"
            ],
            0
        ),
        "true sync 1\n"
    );
    assert_eq!(
        run(&dir, &["-p", "process.features.require_module"], 0),
        "true\n"
    );
    assert_eq!(
        run(
            &dir,
            &[
                "--no-experimental-require-module",
                "-e",
                "try { require('./file.mjs'); } catch(e) { console.log(e.code,process.features.require_module); }"
            ],
            0
        ),
        "ERR_REQUIRE_ESM false\n"
    );
    #[cfg(feature = "workers")]
    {
        fs::write(root.join("workers.cjs"), r#"const {Worker,parentPort}=require('node:worker_threads');
if (parentPort) parentPort.postMessage([process.features.require_module,require('conditional').value]);
else {
  const start=opts=>new Promise((resolve,reject)=>{
    const child=new Worker(__filename,opts);
    child.on('message',resolve);
    child.on('error',reject);
  });
  Promise.all([start({}),start({execArgv:['--require-module']})])
    .then(items=>console.log(JSON.stringify(items)));
}"#).unwrap();
        assert_eq!(
            run(&dir, &["--no-require-module", "workers.cjs"], 0),
            "[[false,\"require\"],[true,\"sync\"]]\n"
        );
    }
}

#[test]
fn require_module_eviction_preserves_live_bindings() {
    let dir = TempDir::new("module_view");
    fs::write(
        dir.path().join("esmview.mjs"),
        "globalThis.times++;export let count=1; export default function(){return ++count}",
    )
    .unwrap();
    fs::write(dir.path().join("bridge.cjs"), r#"globalThis.times=0
const assert = require('node:assert/strict')
const ns = require('./esmview.mjs')
const id = require.resolve('./esmview.mjs')
const mod = require.cache[id]
assert(mod.loaded);assert.equal(mod.parent,module)
assert.equal(mod.exports,ns);assert(module.children.includes(mod))
assert.equal(require(id),ns)
const isNS = require("node:util").types.isModuleNamespaceObject
assert(isNS(ns))
assert.equal(isNS(Object.freeze(Object.assign(Object.create(null),{[Symbol.toStringTag]:'Module'}))),false)
assert.equal(isNS(new Proxy(ns,{})),false)
delete require.cache[id]
const next = require(id)
assert.notEqual(next,ns)
assert.equal(next.default,ns.default)
assert.equal(globalThis.times,1)
import('./esmview.mjs').then(x=>{assert.equal(x.default,ns.default);assert(isNS(x));console.log(globalThis.times,x.default(),ns.count,next.count)})"#).unwrap();
    assert_eq!(run(&dir, &["bridge.cjs"], 0), "1 2 2 2\n");
}

#[test]
fn require_module_cycles_roll_back_commonjs_records() {
    let dir = TempDir::new("module_cycles");
    for (file, source) in [
        ("a.mjs", "import './b.cjs';"),
        ("b.cjs", "require('./a.mjs');"),
        (
            "c.mjs",
            "import {createRequire} from 'node:module';createRequire(import.meta.url)('./d.mjs');",
        ),
        ("d.mjs", "import './c.mjs';"),
        ("pure.mjs", "export {value} from './other.mjs';"),
        ("other.mjs", "import './pure.mjs';export const value=3;"),
    ] {
        fs::write(dir.path().join(file), source).unwrap();
    }
    fs::write(
        dir.path().join("cycles.cjs"),
        r#"const assert=require('node:assert/strict');
for (const name of ['./a.mjs','./b.cjs','./c.mjs']) {
  assert.throws(()=>require(name),{code:'ERR_REQUIRE_CYCLE_MODULE'});
  assert.equal(require.cache[require.resolve(name)],undefined);
}
assert.deepEqual(module.children.map(m=>m.id),[]);
assert.equal(require('./pure.mjs').value,3);
console.log('cycles');"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["cycles.cjs"], 0), "cycles\n");
}

#[test]
fn require_module_reexports_are_discovered_without_execution() {
    let dir = TempDir::new("module_names");
    let root = dir.path();
    let dep = root.join("node_modules/legacy");
    fs::create_dir_all(&dep).unwrap();
    fs::write(root.join("package.json"), r#"{"type":"module"}"#).unwrap();
    fs::write(dep.join("index.js"), "if(globalThis.pick)module.exports=require('./cold.cjs');exports.regular=2;Object.defineProperty(exports,'hidden',{value:4});").unwrap();
    fs::write(
        dep.join("cold.cjs"),
        "globalThis.executed=true;module.exports.conditional=3;",
    )
    .unwrap();
    fs::write(
        root.join("named.mjs"),
        r#"import assert from 'node:assert/strict';
import * as ns from 'legacy';
import {isModuleNamespaceObject} from 'node:util/types';
assert(isModuleNamespaceObject(ns));
assert.equal(ns.hidden,4);
assert.equal(ns.conditional,undefined);
assert.equal(ns.default,ns['module.exports']);
assert.equal(globalThis.executed,undefined);
console.log(Object.keys(ns).join(','));"#,
    )
    .unwrap();
    assert_eq!(
        run(&dir, &["named.mjs"], 0),
        "conditional,default,hidden,module.exports,regular\n"
    );
    fs::write(root.join("explicit.mjs"), "export const ok=true;").unwrap();
    fs::write(
        root.join("explicit.cjs"),
        "require('assert').throws(()=>require('./explicit'),{code:'MODULE_NOT_FOUND'});",
    )
    .unwrap();
    assert_eq!(run(&dir, &["explicit.cjs"], 0), "");
}

#[test]
fn require_module_data_url_identity_includes_fragment() {
    let dir = TempDir::new("module_data");
    fs::write(dir.path().join("urls.mjs"), r#"import assert from 'node:assert/strict'
import {isModuleNamespaceObject} from 'node:util/types'
import * as fixed from "data:text/javascript,globalThis.num%3D(globalThis.num%7C%7C0)%2B1%3Bexport%20default%20import.meta.url#one"
const spec='data:text/javascript,globalThis.num%3D(globalThis.num%7C%7C0)%2B1%3Bexport%20default%20import.meta.url#one'
assert.equal(fixed.default,spec)
assert.equal(fixed,await import(spec))
assert.equal(await import(spec),fixed)
const second=await import(spec.replace('#one','#two'))
assert.notStrictEqual(fixed,second)
assert.equal(globalThis.num,2)
assert.equal((await import("data:text/javascript;base64,ZXhwb3J0IGRlZmF1bHQgNDI=")).default,42)
assert(isModuleNamespaceObject(second))
console.log(globalThis.num, fixed.default.slice(-4), second.default.slice(-4))"#).unwrap();
    assert_eq!(run(&dir, &["urls.mjs"], 0), "2 #one #two\n");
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
console.log(require.resolve(spec) === require('node:path').resolve('node_modules/conditional/sync.mjs'));
Promise.all([import(spec), import('conditional')]).then(([b,c]) => console.log(b.default, b === c));
"#,
    )
    .unwrap();
    assert_eq!(
        run(&dir, &["main.cjs", "conditional"], 0),
        "true sync true\ntrue\nsync true\n"
    );
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — the public source map
// API takes zero-based coordinates. findOrigin and call sites use one-based.
#[test]
fn source_map_api_indexes_sections_and_preserves_coordinates() {
    let dir = TempDir::new("map-api");
    fs::write(
        dir.path().join("app.mjs"),
        r#"
import { SourceMap, getSourceMapsSupport, setSourceMapsSupport } from 'node:module';
import assert from 'node:assert/strict';
const map = {version:3, sources:['input.ts'], names:['fn'], mappings:'EAAAA,G,KAEM;'};
const payload = {version:3, sections:[{offset:{line:2,column:6},map}]};
const raw = new SourceMap(payload, {lineLengths:[10,5,23]});
map.sources[0] = 'changed';
assert.equal(raw.payload.sections[0].map.sources[0], 'input.ts');
assert.deepEqual(raw.findEntry(2,7), {});
assert.deepEqual(raw.findOrigin(3,10), {name:"fn",fileName:"input.ts",lineNumber:1,columnNumber:2});
assert.deepEqual(raw.findOrigin(3,12), {});
assert.equal(raw.findEntry(2,16).originalColumn, 6);
assert.deepEqual(raw.lineLengths, [10,5,23]);
assert.equal(new SourceMap({sources:['x'],mappings:'AAAB'}).findEntry(0,0).originalColumn, -2147483648);
const sorted = new SourceMap({sources:['x'],mappings:'UAAA,FAAE,FAAE'});
assert.equal(sorted.findEntry(0,6).originalColumn, 4);
assert.equal(sorted.findEntry(0,8).originalColumn, 2);
assert.equal(sorted.findEntry(0,10).originalColumn, 0);
assert.equal(process.sourceMapsEnabled, true);
assert.equal(getSourceMapsSupport().nodeModules, true);
assert.throws(() => process.setSourceMapsEnabled(1), /ERR_INVALID_ARG_TYPE/);
assert.throws(() => setSourceMapsSupport(true,{generatedCode:1}), /ERR_INVALID_ARG_TYPE/);
setSourceMapsSupport(true);
assert.equal(getSourceMapsSupport().nodeModules, false);
process.setSourceMapsEnabled(false);
console.log(process.sourceMapsEnabled, getSourceMapsSupport().generatedCode);
"#,
    )
    .unwrap();
    assert_eq!(
        run(&dir, &["--enable-source-maps", "app.mjs"], 0),
        "false false\n"
    );
}

#[test]
fn source_maps_follow_execution_and_leave_custom_formatters_raw() {
    let dir = TempDir::new("maps");
    let base = dir.path();
    fs::create_dir_all(base.join("node_modules/dependency")).unwrap();
    let generated = r#"module.exports={value:42, fail:()=>new Error("mapped")};
//# sourceMappingURL=compiled.js.map"#;
    let map = r#"{"version":3,"sources":["compiled.ts"],"names":[],"mappings":"AAUE"}"#;
    let inline = format!(
        "export const value = 21;\n//# sourceMappingURL=data:application/json,{}",
        map.replace('"', "%22")
    );
    for (name, code) in [
        ("compiled.js", generated),
        ("before.cjs", generated),
        ("compiled.ts", "throw Error('incorrect extension');"),
        ("compiled.js.map", map),
        ("node_modules/dependency/index.js", generated),
        ("node_modules/dependency/compiled.js.map", map),
        ("inline.mjs", inline.as_str()),
        (
            "invalid.cjs",
            "//# sourceMappingURL=data:application/json;base64,AAAA",
        ),
        ("missing.cjs", "//# sourceMappingURL=not-found.map"),
        (
            "literal.cjs",
            "const s=\x60\n//# sourceMappingURL=compiled.js.map\n\x60;",
        ),
    ] {
        fs::write(base.join(name), code).unwrap();
    }
    fs::write(
        base.join("app.cjs"),
        r#"
const {findSourceMap, setSourceMapsSupport} = require('module');
const assert = require('assert/strict');
const {pathToFileURL} = require('url');
require('./before.cjs');
setSourceMapsSupport(true);
assert.equal(findSourceMap(require.resolve('./before.cjs')), undefined);
require('dependency');
assert.equal(findSourceMap(require.resolve('dependency')), undefined);
const mod = require('./compiled.js');
const file = require.resolve('./compiled.js');
assert.equal(mod.value, 42);
assert.equal(require(process.argv[2]), mod);
const map = findSourceMap(file);
assert.equal(findSourceMap(pathToFileURL(file).href), map);
assert.equal(map.lineLengths.length, 2);
assert.equal(map.findEntry(0,0).originalLine, 10);
assert.match(mod.fail().stack.split('\n')[1], /compiled\.ts:11:3/);
const save = Error.prepareStackTrace;
Error.prepareStackTrace = (error, frames) => frames[0].getFileName();
assert.equal(mod.fail().stack, file);
Error.prepareStackTrace = save;
for (const name of ['./invalid.cjs','./missing.cjs','./literal.cjs']) {
  require(name);
  assert.equal(findSourceMap(require.resolve(name)), undefined);
}
import('./inline.mjs').then(({value})=>{
  assert.equal(value, 21);
  const mapped = findSourceMap(require.resolve('./inline.mjs'));
  assert.match(mapped.findEntry(0,0).originalSource, /compiled\.ts$/);
  process.setSourceMapsEnabled(false);
  assert.equal(findSourceMap(file), map);
  assert.match(mod.fail().stack.split('\n')[1], /compiled\.js:1:/);
  console.log('ok');
});
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["app.cjs", "./compiled.js"], 0), "ok\n");
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — report each generated call position.
#[test]
fn source_call_sites_point_to_the_generated_callee() {
    let dir = TempDir::new("call-sites");
    fs::write(
        dir.path().join("positions.cjs"),
        r#"const util = require('node:util');
const {getCallSites} = util;
const a = util.getCallSites(1);
const b = (0, util.getCallSites)(1);
const c = getCallSites(1);
const d = (getCallSites)(1);
const e = (util.getCallSites)(1);
const f = util['getCallSites'](1);
const g = util.getCallSites?.(1);
const h = (true ? getCallSites : null)(1);
console.log([a,b,c,d,e,f,g,h].map(x=>[x[0].lineNumber,x[0].columnNumber].join(':')).join(' '));
"#,
    )
    .unwrap();
    assert_eq!(
        run(&dir, &["positions.cjs"], 0),
        "3:16 4:33 5:11 6:25 7:30 8:31 9:30 10:39\n"
    );
    fs::write(
        dir.path().join("chain.cjs"),
        r#"const x=require("util");const f=x.getCallSites;
const y = x?.getCallSites(1);
const z = x.getCallSites?.(1);
const w = f?.(1);
const u = x?.getCallSites?.(1);
const v = (0,x.getCallSites)?.(1);
console.log([y,z,w,u,v].map(a=>a[0].columnNumber).join(','));
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["chain.cjs"], 0), "14,27,14,28,31\n");
}

// @ref LLP 0019.003#6-source-loader — registration after compilation can
// change a literal require. Its target shares the ordinary filename cache.
#[test]
fn synchronous_hooks_redirect_literals_and_share_the_require_cache() {
    let dir = TempDir::new("require-hooks");
    fs::write(dir.path().join("original.js"), "module.exports = 5").unwrap();
    fs::write(
        dir.path().join("target.cjs"),
        "module.exports = { value: 21 }",
    )
    .unwrap();
    fs::write(
        dir.path().join("main.cjs"),
        r#"
const { registerHooks, createRequire } = require('node:module');
const target = require('node:path').resolve('target.cjs');
let calls = 0;
const first = registerHooks({
  resolve(name, context, next) {
    if (!context.conditions.includes('require')) throw Error('conditions');
    return next(name === './original.js' ? './target.cjs' : name);
  },
  load(url, context, next) {
    if (context.factor !== 2) throw Error('lost context');
    const r = next(url);
    calls++;
    return { ...r, source: r.source.replace('21', String(context.factor * 21)) };
  }
});
const last = registerHooks({load(url, context, next) { return next(url, {factor:2}); }});
const value = require('./original.js');
const other = createRequire(__filename)('./target.cjs');
const filename = require.resolve('./original.js');
console.log(value.value, value === other, calls, filename === target);
first.deregister();
first.deregister();
last.deregister();
console.log(require('./original.js') === value);
delete require.cache[filename];
console.log(require('./original.js'));
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["main.cjs"], 0), "42 true 1 true\ntrue\n5\n");
}

#[test]
fn scoped_loader_hooks_restore_file_format_and_preserve_live_imports() {
    let dir = TempDir::new("scoped_loader_hooks");
    fs::write(
        dir.path().join("data.js"),
        "module.exports = {source:'file'}",
    )
    .unwrap();
    fs::write(
        dir.path().join("main.cjs"),
        r#"
const {registerHooks} = require('node:module');
{
  using hook = registerHooks({load(url, context, next) {
    next(url, context);
    return {format:'module', source:'export const source = "hook"'};
  }});
  console.log(require('./data.js').source);
}
delete require.cache[require.resolve('./data.js')];
console.log(require('./data.js').source);
import('./data.js').then(mod => console.log(mod.source));
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["main.cjs"], 0), "hook\nfile\nhook\n");
}

#[test]
fn synchronous_hooks_retry_failed_loads_and_reject_async_graphs() {
    let dir = TempDir::new("hook-retry");
    fs::write(dir.path().join("value.custom"), "raw bytes").unwrap();
    fs::write(
        dir.path().join("main.cjs"),
        r#"
const { registerHooks } = require('node:module');
let count = 0;
const hooks = registerHooks({
  resolve(spec, context, next) {
    if (spec === 'val' || spec === 'async') return {url:'virtual:' + spec, shortCircuit:true};
    return next(spec);
  },
  load(url, context, next) {
    if (url === 'virtual:val')
      return {source:'export const n=21', format:'module', shortCircuit:true};
    if (url === 'virtual:async')
      return {source:'globalThis.ran=true;await 0', format:'module', shortCircuit:true};
    if (url.endsWith('.custom')) {
      if (!count++) throw Error('retry');
      const source = Buffer.from("import {n} from 'val'; export default n*2");
      return {source, format:'module', shortCircuit:true};
    }
    return next(url);
  }
});
try { require('./value.custom') } catch(e) { console.log(e.message) }
console.log(require('./value.custom').default, count);
try { require('async') } catch(e) { console.log(e.code, !!globalThis.ran) }
hooks.deregister();
const bad = registerHooks({resolve() { return {url:'node:os'} }});
try { require('node:fs') } catch(e) { console.log(e.code) }
bad.deregister();
"#,
    )
    .unwrap();
    assert_eq!(
        run(&dir, &["main.cjs"], 0),
        "retry\n42 2\nERR_REQUIRE_ASYNC_MODULE false\nERR_INVALID_RETURN_PROPERTY_VALUE\n"
    );
}

#[test]
fn synchronous_hooks_can_remove_themselves_during_resolution() {
    let dir = TempDir::new("remove-hook");
    fs::write(dir.path().join("real.mjs"), "export default 42").unwrap();
    fs::write(
        dir.path().join("main.mjs"),
        r#"
import { registerHooks, createRequire } from 'node:module';
const req = createRequire(import.meta.url);
const h = registerHooks({
  resolve(name, context, next) {
    if (name === 'mock') return {shortCircuit:true, url:'memory:mock'};
    h.deregister();
    return next(name);
  },
  load(url) {
    if (url !== 'memory:mock') throw Error('stale hook');
    return {shortCircuit:true, format:'commonjs', source:'module.exports = __filename'};
  }
});
console.log(req('mock'), req.cache[req.resolve('mock')].loaded);
console.log((await import('./real.mjs')).default);
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["main.mjs"], 0), "memory:mock true\n42\n");
}

#[test]
fn synchronous_hooks_distinguish_import_attributes_and_parent_urls() {
    let dir = TempDir::new("hook-attributes");
    fs::write(dir.path().join("number.json"), "42").unwrap();
    fs::write(
        dir.path().join("pre.mjs"),
        r#"
import { registerHooks } from 'node:module';
const url = new URL('./number.json', import.meta.url).href;
registerHooks({
  resolve(spec, context, next) {
    if (spec === 'fixture') {
      const format = context.importAttributes.type === 'json' ? 'json' : 'module';
      return {url, format, shortCircuit:true};
    }
    return next(spec);
  }
});
"#,
    )
    .unwrap();
    fs::write(dir.path().join("input.mjs"),r#"
import * as a from 'fixture' with {type:'json'};
import * as b from 'fixture';
import * as c from 'fixture' with {type:'json'};
const parent = new URL('./dir/item.mjs', import.meta.url);
console.log(a === c, a === b, a.default, b.default, import.meta.resolve('fixture').endsWith('number.json'));
console.log(import.meta.resolve('./missing', parent) === new URL('./dir/missing', import.meta.url).href);
"#).unwrap();
    assert_eq!(
        run(
            &dir,
            &[
                "--import",
                "./pre.mjs",
                "--experimental-import-meta-resolve",
                "input.mjs"
            ],
            0
        ),
        "true false 42 undefined true\ntrue\n"
    );
}

// @ref LLP 0019.003#6-source-loader — resolving a package asset need not load it.
#[test]
fn import_meta_resolves_assets_from_directory_urls() {
    let dir = TempDir::new("meta_assets");
    let modules = dir.path().join("app/node_modules");
    fs::create_dir_all(modules.join("@test/plain/lib")).unwrap();
    fs::create_dir_all(modules.join("mapped")).unwrap();
    fs::write(modules.join("@test/plain/index.js"), "throw 1").unwrap();
    fs::write(modules.join("@test/plain/lib/index.js"), "throw 2").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("index.js", modules.join("@test/plain/link.js")).unwrap();
    fs::write(modules.join("mapped/package.json"),
        r#"{"exports":{"./open":"./asset.txt"}}"#).unwrap();
    fs::write(modules.join("mapped/asset.txt"), "hello").unwrap();
    fs::write(dir.path().join("input.mjs"), r#"
import assert from "node:assert/strict";
const parent = new URL("./app/", import.meta.url);
const get = spec => import.meta.resolve(spec, parent);
const base = parent.href + "node_modules/";
assert.equal(get("@test/plain"), base + "@test/plain/index.js");
for (const tail of ["/", "/lib", "/lib/", "/index", "/missing.svg?x=1#here"]) {
  assert.equal(get("@test/plain" + tail), base + "@test/plain" + tail);
}
if (process.platform !== "win32")
  assert.equal(get("@test/plain/link.js?raw#ok"), base + "@test/plain/index.js?raw#ok");
assert.throws(() => get("@test/plain/a%2Fb"), {code:"ERR_INVALID_MODULE_SPECIFIER"});
assert.equal(get("mapped/open"), base + "mapped/asset.txt");
assert.throws(() => get("mapped/asset.txt"), {code:"ERR_PACKAGE_PATH_NOT_EXPORTED"});
assert.throws(() => get("missing/"), {code:"ERR_MODULE_NOT_FOUND"});
assert.throws(() => import.meta.resolve("pkg", "data:,x"), {code:"ERR_UNSUPPORTED_RESOLVE_REQUEST"});
console.log(import.meta.resolve("./a", "https://example.org/b"));
"#).unwrap();
    let flag = "--experimental-import-meta-resolve";
    assert_eq!(run(&dir, &[flag, "input.mjs"], 0), "https://example.org/a\n");
    let err = run(&dir, &[flag, "-e", "import.meta.resolve('pkg', 'https://example.org/b')"], 1);
    assert!(err.contains("ERR_INVALID_URL"), "{err}");
}

// @ref LLP 0019.003#6-source-loader — application and loader use separate
// realms. Registration synchronously completes initialization and transfer.
#[cfg(feature = "workers")]
#[test]
fn registered_hooks_link_virtual_sources_for_entries_and_workers() {
    let dir = TempDir::new("hook-worker");
    for (name, code) in [
        (
            "setup.mjs",
            r#"
import {register} from 'node:module';
import {MessageChannel,receiveMessageOnPort} from 'node:worker_threads';
process.noDeprecation = true;
const {port1,port2} = new MessageChannel();
register('./hooks.mjs?one', {parentURL:import.meta.url,data:{port:port2,value:40},transferList:[port2]});
if (receiveMessageOnPort(port1).message !== 'ready' || globalThis.privateState) throw Error('initialize');
port1.close();
"#,
        ),
        (
            "hooks.mjs",
            r#"
import {isInternalThread,isMainThread,parentPort} from 'node:worker_threads';
export async function initialize({port,value}) {
  if (!isInternalThread || isMainThread || parentPort !== null) throw Error('loader isolation');
  await new Promise(resolve=>setImmediate(resolve));
  globalThis.privateState = value;
  port.postMessage('ready');
}
export function resolve(specifier,context,next) {
  if (specifier === 'test:value') return {url:specifier,shortCircuit:true};
  return next(specifier,context);
}
export async function load(url,context,next) {
  if (url === 'test:value')
    return {shortCircuit:true,format:'module',source:'export const value='+privateState+';export const url=import.meta.url'};
  if (url.endsWith('.custom'))
    return {shortCircuit:true,format:'module',source:"export {value,url} from 'test:value'"};
  const result = await next(url);
  if (url.endsWith('worker.mjs')) result.source = result.source.toString().replace('before','after');
  return result;
}
"#,
        ),
        ("part.custom", "this is deliberately not JavaScript"),
        ("two.json", r#"{"number":2}"#),
        (
            "worker.mjs",
            r#"
import {parentPort} from 'node:worker_threads';
import {value,url} from './part.custom';
import data from './two.json' with {type:'json'};
parentPort.postMessage([value+data.number,url,import.meta.main,'before'].join(' '));
"#,
        ),
        (
            "app.cjs",
            r#"
const {Worker} = require('node:worker_threads');
new Worker('./worker.mjs').on('message',msg=>console.log(msg));
"#,
        ),
    ] {
        fs::write(dir.path().join(name), code).unwrap();
    }
    assert_eq!(
        run(&dir, &["--import", "./setup.mjs", "app.cjs"], 0),
        "42 test:value true after\n"
    );
}

#[cfg(feature = "workers")]
#[test]
fn hook_chain_redirects_literal_imports_and_shares_one_evaluation() {
    let dir = TempDir::new("hook-chain");
    fs::write(
        dir.path().join("original.mjs"),
        "throw Error('untransformed module');",
    )
    .unwrap();
    fs::write(dir.path().join("first.mjs"),r#"
export function resolve(name,context,next) {
  if (name === './redirect.mjs') return {url:'virtual:target',shortCircuit:true};
  return next(name);
}
export async function load(url,context,next) {
  if (url !== 'virtual:target') return next(url);
  return {format:'module',shortCircuit:true,source:'await 0;globalThis.count=(globalThis.count||0)+1;export default 41'};
}
"#).unwrap();
    fs::write(
        dir.path().join("app.mjs"),
        r#"
import {register} from 'node:module';
process.noDeprecation = true;
register('./first.mjs',import.meta.url);
const second = `
export function resolve(s,c,next) { return next(s==='./original.mjs' ? './redirect.mjs' : s) }
export async function load(url,c,next) {
  const result=await next(url);
  if (url==='virtual:target') result.source=result.source.replace('41','42');
  return result;
}`;
register('data:text/javascript,'+encodeURIComponent(second));
const [a,b] = await Promise.all([import('./original.mjs'),import(process.argv[2])]);
console.log(a.default,a===b,globalThis.count);
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["app.mjs", "./original.mjs"], 0), "42 true 1\n");
}

#[cfg(feature = "workers")]
#[test]
fn hook_registration_reports_initialization_and_chain_errors() {
    let dir = TempDir::new("hook-errors");
    fs::write(dir.path().join("app.mjs"),r#"
import {register} from 'node:module';
process.noDeprecation = true;
function add(source){register('data:text/javascript,'+encodeURIComponent(source))}
for (const body of ["throw Object.assign(new Error('setup'), {code:'FAILED'})","await new Promise(()=>{})"]) {
  try {add('export async function initialize(){'+body+'}')} catch(e) {console.log(e.code)}
}
add("export const resolve = () => ({url:'demo:missing'})");
try {await import('demo:missing')} catch(e) {console.log(e.code)}
"#).unwrap();
    assert_eq!(
        run(&dir, &["app.mjs"], 0),
        "FAILED\nERR_ASYNC_LOADER_REQUEST_NEVER_SETTLED\nERR_LOADER_CHAIN_INCOMPLETE\n"
    );
}

#[cfg(all(feature = "workers", unix))]
#[test]
fn file_workers_can_write_to_standard_descriptors() {
    let dir = TempDir::new("worker-write");
    fs::write(
        dir.path().join("write.cjs"),
        r#"
const fs=require('node:fs');
fs.writeFileSync(1,'hello');
fs.writeSync(1,Buffer.from(' worker\n'));
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("app.cjs"),
        "new (require('node:worker_threads').Worker)('./write.cjs');",
    )
    .unwrap();
    assert_eq!(run(&dir, &["app.cjs"], 0), "hello worker\n");
}
