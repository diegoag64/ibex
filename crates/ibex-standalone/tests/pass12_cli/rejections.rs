//! @ref LLP 0019.003#4-scheduling — exercise the process hooks in the real
//! runner. The identity checks also cover moves while listeners allocate.
use super::{Command, TempDir, ibex_bin};

#[test]
fn fatal_exit_status_changes_do_not_hide_the_diagnostic() {
    let dir = TempDir::new("fatal_exit");
    let entry = dir.path().join("exit.cjs");
    let exe = dir.path().join("exit");
    std::fs::write(&entry, r#"
const mode = process.env.IBEX_EXIT_TEST;
process.exitCode = 17;
process.on("uncaughtExceptionMonitor",() => console.log("monitor"));
process.on("exit",code => {
  console.log("exit",code);
  if (mode === "before") process.exitCode = 0;
  if (mode === "entry" || mode === "tick") process.exitCode = 51;
});
function fail() { throw new Error("original failure"); }
if (mode === "entry") fail();
if (mode === "tick") process.nextTick(fail);
if (mode === "timer") setTimeout(fail,1);
if (mode === "before") process.once("beforeExit",fail);
"#).unwrap();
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
        for (mode, status) in [("before", 0), ("entry", 51), ("tick", 51), ("timer", 1)] {
            let out = command
                .env("IBEX_EXIT_TEST", mode)
                .env("IBEX_GC_STRESS", "1")
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(status), "{mode}: {out:?}");
            assert_eq!(out.stdout, b"monitor\nexit 1\n");
            assert!(String::from_utf8_lossy(&out.stderr).contains("original failure"), "{out:?}");
        }
    }
}

// @ref LLP 0019.003#6-source-loader — apply report options before user code.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn uncaught_report_preserves_the_original_failure() {
    use std::fs;
    let dir = TempDir::new("report");
    fs::create_dir(dir.path().join("logs")).unwrap();
    fs::write(
        dir.path().join("emit.cjs"),
        r#"const {report:r} = require("node:process");
const assert = require("node:assert/strict");
assert.equal(r.excludeEnv,true);
assert.equal(r.excludeNetwork,true);
assert.equal(r.directory,"logs");
assert.equal(r.compact,true);
assert.equal(r.reportOnUncaughtException,true);
assert.equal(r.filename,"exit.json");
assert.equal(process.execArgv.includes("--report-exclude-env"),false);
const err = Object.assign(new Error("fixture failure"),{code:"SAMPLE"});
assert.equal(r.writeReport("first.json",err),"first.json");
setImmediate(()=>{throw err});
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("read.cjs"),
        r#"const fs = require("node:fs");
const assert = require("node:assert/strict");
for (const name of ["first.json","exit.json"]) {
  const raw = fs.readFileSync("logs/"+name,"utf8");
  assert.equal(raw.trim().split("\n").length,1);
  const {header:h,javascriptStack:s,...rest} = JSON.parse(raw);
  assert.equal(h.filename,name);
  assert.equal(h.trigger,name==="first.json"?"API":"Exception");
  assert(!("environmentVariables" in rest));
  assert(!("networkInterfaces" in h));
  assert.equal(s.errorProperties.code,"SAMPLE");
  assert.equal(s.message,"Error: fixture failure");
}
console.log("ok");
"#,
    )
    .unwrap();
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .env_clear()
        .env("NODE_OPTIONS", "--report-exclude-env --report-exclude-network --report-filename=ignore.json --no-report-compact")
        .args(["--report-dir", "logs", "--report-filename=exit.json", "--report-compact",
            "--report-uncaught-exception", "emit.cjs"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("fixture failure"), "{out:?}");
    let check = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .env_clear()
        .arg("read.cjs")
        .output()
        .unwrap();
    assert!(check.status.success() && check.stderr.is_empty(), "{check:?}");
    assert_eq!(check.stdout, b"ok\n");
}

fn check(name: &str, script: &str, flags: &[&str], args: &[&str], code: i32, expected: &str) {
    let dir = TempDir::new("rejection");
    std::fs::write(dir.path().join(name), script).unwrap();
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .env("IBEX_GC_STRESS", "1")
        .args(flags)
        .arg(name)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{flags:?} {args:?} {out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        expected,
        "{flags:?} {args:?}"
    );
}

#[test]
fn rejects_after_ticks_and_reports_each_late_catch_once() {
    check(
        "turn.mjs",
        r#"
import assert from 'node:assert/strict';
import {AsyncLocalStorage} from 'node:async_hooks';
const store = new AsyncLocalStorage();
const trace = [];
let p, other;
const late = [];
process.on('unhandledRejection',(reason,promise) => {
  if (promise === other) {
    trace.push('also reported');
    return;
  }
  assert.equal(store.getStore(),reason.request);
  assert.equal(promise,p[reason.index]);
  trace.push(reason.index);
  late.push(promise);
  if (!reason.index) {
    other.catch(() => {});
    const nested = Promise.reject('caught on next tick');
    process.nextTick(() => nested.catch(() => {}));
  }
});
process.on('rejectionHandled',promise => {
  assert.equal(promise,late.shift());
  trace.push('handled');
});
const caught = Promise.reject('after microtasks');
Promise.resolve().then(() => process.nextTick(() => caught.catch(() => {})));
p = Array.from({length:96},(_,index) => store.run('req'+index,() =>
  Promise.reject({index,request:'req'+index})));
other = Promise.reject('already in the batch');
setImmediate(() => {
  assert.equal(trace.pop(),'also reported');
  assert.deepEqual(trace,Array.from({length:96},(_,i) => i));
  for (const promise of p) {
    promise.catch(() => {});
    promise.catch(() => {});
  }
  setImmediate(() => {
    assert.equal(trace.length,192);
    assert.equal(late.length,0);
    console.log('ok');
  });
});
"#,
        &[],
        &[],
        0,
        "ok",
    );
}

#[test]
fn rejection_modes_with_and_without_a_listener() {
    let script = r#"
const assert = require('node:assert/strict');
const error = Error('reason');
const events = [];
const check = (err,origin) => {
  assert.equal(err,error);
  assert.equal(origin,'unhandledRejection');
};
process.on('uncaughtExceptionMonitor',(err,origin) => { check(err,origin); events.push('monitor'); });
process.on('uncaughtException',(err,origin) => { check(err,origin); events.push('exception'); });
process.on('warning',w => events.push(w.name));
if (process.argv[2] === 'observe') {
  process.on('unhandledRejection',(reason,promise) => {
    assert.equal(reason,error);
    assert.equal(promise,rejected);
    events.push('rejection');
  });
}
process.on('exit',code => console.log(events.concat('exit'+code).join(' ')));
const rejected = Promise.reject(error);
process.nextTick(() => events.push('tick'));
Promise.resolve().then(() => events.push('reaction'));
setImmediate(() => events.push('timer'));
"#;
    let warnings = "UnhandledPromiseRejectionWarning UnhandledPromiseRejectionWarning";
    for (mode, observed, quiet, status) in [
        ("throw", "rejection", "monitor exception", 0),
        (
            "strict",
            "monitor exception rejection",
            "monitor exception WARN",
            0,
        ),
        ("warn", "rejection WARN", "WARN", 0),
        ("warn-with-error-code", "rejection", "WARN", 1),
        ("none", "rejection", "", 0),
    ] {
        let flag = format!("--unhandled-rejections={mode}");
        for (arg, events, code) in [("observe", observed, 0), ("quiet", quiet, status)] {
            let expected = format!("tick reaction {events} timer exit{code}")
                .replace("WARN", warnings)
                .replace("  ", " ");
            check(
                "modes.cjs",
                script,
                &["--no-warnings", &flag],
                &[arg],
                code,
                &expected,
            );
        }
    }
}

#[test]
fn uncaught_entry_errors_preserve_identity_and_origin() {
    let script = r#"
const trace = [];
const fault = new Error('entry');
process.on('uncaughtExceptionMonitor',(err,origin) => trace.push('monitor',err === fault,origin));
process.on('uncaughtException',(err,origin) => trace.push('caught',err === fault,origin));
setImmediate(() => trace.push('next'));
process.on('exit',code => console.log(trace.concat('exit',code).join(' ')));
throw fault;
"#;
    check(
        "entry.cjs",
        script,
        &[],
        &[],
        0,
        "monitor true uncaughtException caught true uncaughtException next exit 0",
    );
    check(
        "entry.mjs",
        script,
        &[],
        &[],
        0,
        "monitor true unhandledRejection caught true unhandledRejection next exit 0",
    );
    let later = script.replace(
        "throw fault;",
        "await new Promise(resolve => setImmediate(resolve)); throw fault;",
    );
    check(
        "await.mjs",
        &later,
        &[],
        &[],
        0,
        "next monitor true unhandledRejection caught true unhandledRejection exit 0",
    );
}

// @ref LLP 0019.003#6-source-loader — a deferred import can observe a
// rejection via top-level await before the first rejection checkpoint.
#[test]
fn import_attaches_await_before_rejection_reporting() {
    let dir = TempDir::new("retry_import");
    std::fs::write(
        dir.path().join("shared.mjs"),
        r#"
export let fail;
export const pending = new Promise((_,reject) => { fail = reject; });
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("wait.mjs"),
        r#"
import {pending} from './shared.mjs';
await pending;
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("entry.cjs"),
        r#"
const assert = require('node:assert/strict');
const {fail} = require('./shared.mjs');
assert.throws(() => require('./wait.mjs'),{code:'ERR_REQUIRE_ASYNC_MODULE'});
const error = Error('rejected');
const name = process.argv[2];
const task = name ? import(name) : import('./wait.mjs');
task.catch(reason => console.log('caught',reason === error));
Promise.resolve().then(() => console.log('reaction'));
setImmediate(() => console.log('next'));
fail(error);
"#,
    )
    .unwrap();
    for args in [&[][..], &["./wait.mjs"][..]] {
        assert_eq!(
            super::run_node_fixture(&dir, "entry.cjs", args),
            "reaction\ncaught true\nnext\n"
        );
    }
}

#[test]
fn fatal_rejection_emits_exit_before_a_timer_can_run() {
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args([
            "-e",
            r#"
process.on('exit',code => console.log('exit',code));
process.on('uncaughtExceptionMonitor',(err,origin) => console.log(err.message,origin));
setImmediate(() => console.log('unexpected timer'));
Promise.reject(new Error('fatal'));
"#,
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(out.stdout, b"fatal unhandledRejection\nexit 1\n");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Error: fatal"),
        "{out:?}"
    );
}

#[cfg(feature = "net")]
#[test]
fn rejected_handler_after_write_head_closes_without_another_response() {
    check(
        "aborted.mjs",
        r#"
import assert from 'node:assert/strict';
import events from 'node:events';
import {createServer,get} from 'node:http';
events.captureRejections = true;
const server = createServer(async (req,res) => {
  res.writeHead(200);
  throw Error('late failure');
});
events.captureRejections = false;
await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
await new Promise((resolve,reject) => {
  get({host:'127.0.0.1',port:server.address().port,agent:false},
    () => reject(Error('received replacement response'))).once('error',err => {
      assert.equal(err.code,'ECONNRESET');
      resolve();
    });
});
await new Promise(resolve => server.close(resolve));
console.log('ok');
"#,
        &[],
        &[],
        0,
        "ok",
    );
}

#[cfg(feature = "net")]
#[test]
fn queued_request_writes_preserve_bytes_and_callback_order_across_batches() {
    check(
        "batch.mjs",
        r#"
import assert from 'node:assert/strict';
import {createServer,request} from 'node:http';
const payload = Array.from({length:72},(_,i) => i+' '+('x'.repeat(1000))+'ø');
let body = '', callbacks = 0;
const server = createServer((req,res) => {
  req.setEncoding('utf8');
  req.on('data',chunk => {body += chunk;});
  req.on('end',() => {
    assert.equal(body,payload.join(''));
    res.end('ok');
  });
});
await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
const req = request({
  host:'127.0.0.1', port:server.address().port, method:'POST', agent:false
},res => {
  res.resume();
  res.on('end',() => server.close(() => console.log('sent',callbacks)));
});
payload.forEach((item,i) => req.write(item,err => {
  assert.ifError(err);
  assert.equal(callbacks++,i);
}));
req.end();
"#,
        &[],
        &[],
        0,
        "sent 72",
    );
}

#[cfg(feature = "net")]
#[test]
fn rejected_server_handlers_close_tcp_or_send_clean_http_error() {
    check(
        "server.mjs",
        r#"
import assert from 'node:assert/strict';
import events from 'node:events';
import {createServer,get} from 'node:http';
import * as net from 'node:net';
events.captureRejections = true;
const server = createServer(async (req,res) => {
  res.setHeader('x-partial','unfinished');
  await Promise.resolve();
  throw new Error('handler failed');
});
const tcpError = new Error('unavailable');
let failed = false;
const tcp = net.createServer(async socket => {
  socket.once('error',err => { assert.equal(err,tcpError); failed = true; });
  throw tcpError;
});
events.captureRejections = false;
for (const s of [server,tcp])
  await new Promise(resolve => s.listen(0,'127.0.0.1',resolve));
await new Promise((resolve,reject) => {
  get({host:'127.0.0.1',port:server.address().port,agent:false},res => {
    assert.equal(res.statusCode,500);
    assert.equal(res.headers['x-partial'],undefined);
    let body = '';
    res.setEncoding('utf8');
    res.on('data',chunk => {body += chunk;});
    res.on('end',() => {
      assert.equal(body,'Internal Server Error');
      resolve();
    });
  }).on('error',reject);
});
await new Promise(resolve => net.connect(tcp.address().port,'127.0.0.1').on('close',resolve));
assert(failed);
for (const s of [server,tcp]) await new Promise(resolve => s.close(resolve));
console.log('ok');
"#,
        &[],
        &[],
        0,
        "ok",
    );
}

#[test]
fn capture_callback_precedes_auxiliary_callbacks_and_process_listeners() {
    check(
        "capture.cjs",
        r#"
const assert = require('node:assert/strict');
const events = require('node:events');
const p = require('node:process');
assert.equal(events.usingDomains, false);
assert.equal(p.domain, null);
assert.throws(() => p.setUncaughtExceptionCaptureCallback(undefined), {code:'ERR_INVALID_ARG_TYPE'});
assert.throws(() => p.addUncaughtExceptionCaptureCallback(null), {code:'ERR_INVALID_ARG_TYPE'});
const log = [];
const fail = id => { throw new Error(id); };
p.on('uncaughtExceptionMonitor',(err,origin) => log.push('monitor-'+err.message+'-'+origin));
p.on('uncaughtException',err => log.push('fallback-'+err.message));
p.setUncaughtExceptionCaptureCallback(err => {
  log.push('primary-'+err.message);
  p.setUncaughtExceptionCaptureCallback(null);
});
assert.throws(() => p.setUncaughtExceptionCaptureCallback(fail),
  {code:'ERR_UNCAUGHT_EXCEPTION_CAPTURE_ALREADY_SET'});
p.addUncaughtExceptionCaptureCallback(err => { log.push('old-'+err.message); return false; });
p.addUncaughtExceptionCaptureCallback(err => {
  log.push('new-'+err.message);
  return err.message === 'b';
});
assert(p.hasUncaughtExceptionCaptureCallback());
for (const id of ['a','b','c']) p.nextTick(fail,id);
p.once('beforeExit',() => {
  console.log(p.hasUncaughtExceptionCaptureCallback(), log.join(' '));
});
"#,
        &[],
        &[],
        0,
        "false monitor-a-uncaughtException primary-a monitor-b-uncaughtException new-b monitor-c-uncaughtException new-c old-c fallback-c",
    );
}

#[test]
fn domains_isolate_concurrent_file_errors_and_forward_owned_events() {
    check(
        "scopes.mjs",
        r#"
import assert from 'node:assert/strict';
import domains, {create, Domain} from 'node:domain';
import {EventEmitter} from 'node:events';
import {AsyncLocalStorage, AsyncResource} from 'node:async_hooks';
import {stat} from 'node:fs';
import {createRequire} from 'node:module';
const require = createRequire(import.meta.url);
assert.equal(domains,require('domain'));
assert.equal(EventEmitter.usingDomains,true);
const parent = new Domain(), child = create();
const emitter = new EventEmitter();
const log = [];
child.on('error',err => {
  log.push([err.message,err.domain === child,err.domainThrown,process.domain === parent].join('/'));
});
parent.run(() => child.run(() => {
  child.add(emitter);
  const err = new Error('event');
  assert.equal(emitter.emit('error',err),false);
  assert.equal(err.domainEmitter,emitter);
  assert.equal(Object.keys(err).includes('domain'),false);
  assert.equal(domains.active,child);
  assert.deepEqual(domains._stack,[parent,child]);
  assert.equal(new AsyncResource('probe').domain,child);
  const bound = child.bind(function (n) { return this.value + n; });
  assert.equal(bound.call({value:5},2),7);
  const intercepted = child.intercept(n => n+3);
  assert.equal(intercepted(null,2),5);
}));
child.remove(emitter);
assert.throws(() => emitter.emit('error',new Error('detached')),/detached/);
const local = new AsyncLocalStorage();
let count = 0;
for (let id = 0; id < 8; ++id) {
  const d = create();
  d.on('error',err => {
    if (err.message !== String(id) || err.domain !== d || !err.domainThrown ||
        local.getStore() !== id || process.domain === d) process.exit(2);
    if (++count === 8) console.log(log.join(','),count);
  });
  local.run(id,() => parent.run(() => d.run(async () => {
    await 1;
    assert.deepEqual(domains._stack,[d]);
    stat('.',(err,info) => {
      assert.ifError(err);
      assert(info.isDirectory());
      assert.equal(process.domain,d);
      throw new Error(String(id));
    });
  })));
}
"#,
        &[],
        &[],
        0,
        "event/true/false/true 8",
    );
}

#[test]
fn nested_domain_handler_failure_reaches_its_parent() {
    check(
        "nested.cjs",
        r#"
const domain = require('node:domain');
const outer = domain.create(), inner = domain.create();
process.on('uncaughtExceptionMonitor',e => console.log(e.message,process.domain === inner));
outer.on('error',e => console.log('outer',e.message,e.domain === outer));
inner.on('error',e => {
  console.log('inner',e.domainThrown,process.domain === outer);
  throw Error('replacement');
});
process.on('beforeExit',() => console.log('empty',domain._stack.length));
outer.run(() => inner.run(() => { throw Error('original'); }));
"#,
        &[],
        &[],
        0,
        "original true\ninner true true\nouter replacement true\nempty 0",
    );
}

#[test]
fn domain_observes_rejection_before_process_without_decorating_the_reason() {
    check(
        "reject.cjs",
        r#"
const {create} = require('domain');
const d = create();
process.on('unhandledRejection',() => process.exit(2));
d.on('error',err => console.log(err.message, process.domain === d, 'domainThrown' in err));
d.run(() => Promise.reject(new Error('rejected')));
"#,
        &[],
        &[],
        0,
        "rejected false false",
    );
}

// @ref LLP 0019.003#4-scheduling — async tracking can start partway
// through a batch. Report each throw once, in the originating context.
#[test]
fn mixed_ticks_keep_the_receiver_arguments_and_throw_context() {
    check(
        "mixed.cjs",
        r#"'use strict';
const log = [];
const {AsyncLocalStorage} = require('node:async_hooks');
let storage;
process.on('uncaughtException',e=>log.push(e.message,storage?.getStore() || 'root'));
process.nextTick(function() {
  log.push(this===undefined,arguments.length);
  process.nextTick(()=>log.push('nested'));
  throw Error('plain');
});
process.nextTick(function(x,y) {log.push(this===undefined,x,y)},'with','args');
process.nextTick((a,b)=>{ throw Error(a+b); },'with','args');
storage = new AsyncLocalStorage();
storage.run('inside',()=>process.nextTick(()=>{throw Error('captured')}));
process.nextTick(()=>log.push('last'));
Promise.resolve().then(()=>console.log(log.join(' ')));
"#,
        &[],
        &[],
        0,
        "true 0 plain root true with args withargs root captured inside last nested",
    );
}

// @ref LLP 0019.003#4-scheduling — streams must see nextTick replacement
// and the transition to tracked ticks between end and close.
#[test]
fn stream_ticks_honor_replacement_and_late_tracking() {
    check(
        "stream-ticks.cjs",
        r#"'use strict';
const assert = require('node:assert/strict');
const {Readable} = require('node:stream');
const {AsyncLocalStorage,executionAsyncResource} = require('node:async_hooks');
const stream = new Readable({read(){}});
const original = process.nextTick;
let store, observed = 0;
const trace = [];
stream.on('end',()=>{
  trace.push('end');
  store = new AsyncLocalStorage();
  store.enterWith('inside end');
});
stream.on('close',()=>{
  trace.push('close');
  assert.equal(store.getStore(),'inside end');
  assert.equal(typeof executionAsyncResource().callback,'function');
  console.log(trace.join('/'));
});
process.nextTick = function(fn,...args) {
  assert.equal(this,process);
  observed++;
  return original.call(this,fn,...args);
};
stream.resume();
assert.ok(observed>0);
const scheduled = observed;
stream.push(null);
assert.ok(observed>scheduled);
process.nextTick = original;
"#,
        &[],
        &[],
        0,
        "end/close",
    );
}
