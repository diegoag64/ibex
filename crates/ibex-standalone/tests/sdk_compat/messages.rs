//! @ref LLP 0019.003#45-worker-threads — exercise standalone message channels, including
//! worker startup, synchronous receive and queued delivery under GC stress.
#[cfg(feature = "workers")]
use super::check_source;
use super::{Command, TempDir, check_node_entry, ibex_bin};

fn check_both(name: &str, script: &str, expected: &str) {
    let dir = TempDir::new("ports");
    let entry = dir.path().join(name);
    std::fs::write(&entry, script).unwrap();
    check_node_entry(&entry, expected);
}

#[cfg(feature = "workers")]
#[test]
fn quota_errors_keep_optional_values_in_worker_packets() {
    check_source(
        "quota.mjs",
        r#"import assert from "node:assert/strict";
import {Worker, isMainThread, parentPort, workerData} from "node:worker_threads";
if (isMainThread) {
  const err = new QuotaExceededError("out of space", {requested:7});
  const worker = new Worker(new URL(import.meta.url), {workerData:[err,err]});
  worker.once("message", copy => {
    assert.ok(copy instanceof QuotaExceededError);
    assert.equal(copy.message, err.message);
    assert.equal(copy.stack, err.stack);
    assert.equal(copy.requested, 7);
    assert.equal(copy.quota, null);
    console.log("ok");
  });
} else {
  assert.equal(workerData[0],workerData[1]);
  assert.ok(workerData[0] instanceof QuotaExceededError);
  parentPort.postMessage(workerData[0]);
}"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — settings belong to the querying VM.
#[cfg(all(feature = "workers", any(target_os = "macos", target_os = "linux")))]
#[test]
fn worker_report_uses_its_own_thread_and_settings() {
    check_source(
        "report.mjs",
        r#"import {Worker, isMainThread, threadId, parentPort} from "node:worker_threads";
import {report} from "node:process";
import assert from "node:assert/strict";
if (isMainThread) {
  const worker = new Worker(new URL(import.meta.url));
  const id = worker.threadId;
  worker.once("message",row=>{
    assert.deepEqual(row,[id,process.pid,false]);
    assert.equal(report.excludeEnv,false);
    console.log("ok");
  });
} else {
  report.excludeEnv = true;
  const result = report.getReport();
  assert.equal(result.header.threadId,threadId);
  parentPort.postMessage([result.header.threadId,result.header.processId,"environmentVariables" in result]);
}
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — changing the shared environment
// updates the clock rules, moving the environment into shared storage does not.
#[cfg(all(feature = "workers", feature = "intl"))]
#[test]
fn local_time_workers_and_script_realms() {
    check_source(
        "zones.mjs",
        r#"import assert from 'node:assert/strict'
import {createContext, runInContext} from 'node:vm'
import {Worker, isMainThread, parentPort, SHARE_ENV} from 'node:worker_threads'
const offset = () => new Date('2026-07-01T04:30Z').getTimezoneOffset()
if (isMainThread) {
  process.env.TZ = 'Europe/London'
  const ctx = createContext({})
  const read = () => runInContext("new Date('2026-07-01T04:30Z').getTimezoneOffset()", ctx)
  assert.equal(read(), -60)
  process.env.TZ = 'America/New_York'
  assert.equal(read(), 240)
  const launch = env => new Promise((resolve, reject) => {
    const worker = new Worker(new URL(import.meta.url), {env})
    worker.once('error', reject)
    worker.once('message', resolve)
    assert.equal(offset(), 240)
    worker.postMessage('start')
  })
  assert.deepEqual(await launch({TZ:'Asia/Kathmandu'}), [240, 240])
  assert.equal(process.env.TZ, 'America/New_York')
  assert.deepEqual(await launch(SHARE_ENV), [240, -540])
  assert.equal(new Intl.DateTimeFormat().resolvedOptions().timeZone, 'Asia/Tokyo')
  assert.equal(process.env.TZ, 'Asia/Tokyo')
  delete process.env.TZ
  process.env.TZ = 'Asia/Kolkata'
  assert.equal(offset(), -330)
  console.log('ok')
} else {
  parentPort.once('message', () => {
    const before = offset()
    process.env.TZ = 'Asia/Tokyo'
    parentPort.postMessage([before, offset()])
  })
}
"#,
        "ok\n",
    );
}

#[cfg(feature = "workers")]
#[test]
fn worker_environment_follows_only_explicit_sharing() {
    check_source(
        "sharing.mjs",
        r#"import assert from "node:assert/strict";
import {inspect} from "node:util";
import {once} from "node:events";
import {Worker, SHARE_ENV, workerData, parentPort} from "node:worker_threads";

const env = process.env;
function worker(role,env) {
  return new Worker(new URL(import.meta.url),{workerData:role,env});
}
const done = async w => assert.deepEqual(await once(w,"exit"),[0]);
if (!parentPort) {
  env.IBEX_FROM_MAIN = "initial";
  env.IBEX_REMOVE = "old";
  delete env.IBEX_FROM_CHILD;
  const w = worker("shared",SHARE_ENV);
  const ready = once(w,"message");
  env.IBEX_FROM_MAIN = 42;
  w.postMessage("start");
  assert.deepEqual(await ready,["ready"]);
  assert.equal(process.env,env);
  assert.equal("IBEX_REMOVE" in env,false);
  assert.equal(Object.hasOwn(env,"IBEX_FROM_CHILD"),true);
  assert.equal(Object.getOwnPropertyDescriptor(env,"IBEX_FROM_CHILD").value,"✓");
  // The bounded inspector may abbreviate long build environments.
  assert.ok(inspect(env) === inspect({...env}));
  assert.equal(structuredClone(env).IBEX_FROM_CHILD,"✓");
  assert.equal({...env}.IBEX_FROM_CHILD,"✓");
  assert.equal(Object.keys(env).includes("IBEX_REMOVE"),false);
  await done(worker("copy"));
  assert.equal(env.IBEX_FROM_CHILD,"✓");
  assert.throws(()=>Object.defineProperty(env,"IBEX_BAD",{value:1}),
                {code:"ERR_INVALID_OBJECT_DEFINE_PROPERTY"});
  assert.throws(()=>Object.defineProperty(env,"IBEX_BAD",{get(){}}),
                {code:"ERR_INVALID_OBJECT_DEFINE_PROPERTY",message:/accessor/});
  const finished = done(w);
  delete env.IBEX_FROM_MAIN;
  w.postMessage("finish");
  await finished;
  assert.equal(env.IBEX_FROM_CHILD,"last");
  console.log("shared");
} else if (workerData === "shared") {
  await once(parentPort,"message");
  assert.equal(env.IBEX_FROM_MAIN,"42");
  delete env.IBEX_REMOVE;
  Object.defineProperty(env,"IBEX_FROM_CHILD",
    {value:"✓",writable:true,enumerable:true,configurable:true});
  const finish = once(parentPort,"message");
  parentPort.postMessage("ready");
  await finish;
  assert.equal(env.IBEX_FROM_MAIN,undefined);
  assert.equal(env.IBEX_FROM_CHILD,"✓");
  env.IBEX_FROM_CHILD = "last";
} else if (workerData === "copy") {
  assert.equal(env.IBEX_FROM_CHILD,"✓");
  await done(worker("nested",SHARE_ENV));
  assert.equal(env.IBEX_FROM_CHILD,"nested");
} else {
  env.IBEX_FROM_CHILD = "nested";
}"#,
        "shared\n",
    );
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — keep instrumentation
// local to one source VM, including the node:crypto and global alias.
#[cfg(all(feature = "workers", feature = "crypto"))]
#[test]
fn source_clock_and_random_hooks_are_private_to_each_worker() {
    check_source(
        "clock-worker.mjs",
        r#"import assert from "node:assert/strict";
import {Worker,isMainThread,parentPort} from "node:worker_threads";
import {webcrypto,subtle} from "node:crypto";
assert.equal(crypto,webcrypto);
assert.equal(subtle,crypto.subtle);
assert(crypto instanceof Crypto);
const receiver = Object.create(Crypto.prototype);
assert.throws(() => receiver.randomUUID(), TypeError);
assert.throws(() => receiver.getRandomValues(new Uint8Array(3)), TypeError);
assert.throws(() => receiver.subtle, TypeError);
if (isMainThread) {
  const fill = crypto.getRandomValues;
  const uuid = crypto.randomUUID;
  let reads = 0;
  crypto.getRandomValues = function(view) { reads++; return fill.call(this,view); };
  crypto.randomUUID = function() { reads++; return uuid.call(this); };
  const a = new Uint8Array(4);
  assert.equal(webcrypto.getRandomValues(a),a);
  assert.equal(webcrypto.randomUUID().length,36);
  Math.random = () => 2;
  Date.now = () => 0;
  const w = new Worker(new URL(import.meta.url));
  const stamp = await new Promise((resolve,reject) => {
    w.once("error",reject);
    w.once("message",resolve);
  });
  assert(stamp instanceof Date);
  assert.equal(stamp.getTime(),123);
  assert.equal(reads,2);
  delete crypto.getRandomValues;
  delete crypto.randomUUID;
  assert.equal(crypto.getRandomValues,fill);
  assert.equal(crypto.randomUUID,uuid);
  console.log("isolated");
} else {
  assert(Math.random() < 1);
  assert(Date.now() > 0);
  assert.equal(Object.hasOwn(crypto,"getRandomValues"),false);
  assert.equal(Object.hasOwn(crypto,"randomUUID"),false);
  parentPort.postMessage(new Date(123));
}"#,
        "isolated\n",
    );
}

#[cfg(feature = "workers")]
#[test]
fn worker_startup_and_exit_errors_reach_the_parent_in_order() {
    check_source(
        "worker-failure.mjs",
        r#"import {Worker} from "node:worker_threads";
import {writeFileSync} from "node:fs";
import assert from "node:assert/strict";

function collect(entry,options) {
  return new Promise(resolve=>{
    const w = new Worker(entry,options);
    const events = [];
    w.on("error",e=>events.push(e));
    w.once("exit",code=>resolve([...events,code]));
  });
}
const broken = new URL("./broken.cjs",import.meta.url);
writeFileSync(broken,"const value = ;");
const [error,code] = await collect(broken);
assert.equal(error.constructor,SyntaxError);
assert.equal(code,1);
for (const status of [0,98]) {
  const [failure,final] = await collect(`
    const e = new TypeError("before");
    process.on("exit",code=>{
      e.message = "after " + code;
      process.exitCode = ${status};
    });
    throw e;
  `,{eval:true});
  assert.equal(failure.constructor,TypeError);
  assert.equal(failure.message,"after 1");
  assert.equal(final,status);
}
const [idle,status] = await collect(`
  const err = new Error("idle");
  process.once("beforeExit",() => { throw err; });
  process.once("exit",code => { err.code = "EXIT_" + code; });
`,{eval:true});
assert.equal(idle.message,"idle");
assert.equal(idle.code,"EXIT_1");
assert.equal(status,1);
console.log("reported");"#,
        "reported\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — retain the original failure even
// when another exception prevents formatting its stack.
#[cfg(feature = "workers")]
#[test]
fn uncaught_worker_error_preserves_fields_and_file_cause() {
    check_source(
        "worker-cause.mjs",
        r#"import {Worker,isMainThread,workerData} from "node:worker_threads";
import {statSync} from "node:fs";
import assert from "node:assert/strict";

if (!isMainThread) {
  let cause;
  try { statSync("./missing-worker-entry"); }
  catch (e) { cause = e; }
  const err = new TypeError("task failed",{cause});
  err.code = "E_TASK";
  err.name = "TaskError";
  Object.defineProperty(err,"status",{value:503});
  Object.defineProperty(err,"extra",{get(){ return {attempt:2}; }});
  Object.defineProperty(err,"bad",{get(){ throw Error("getter"); }});
  if (workerData === "format") Error.prepareStackTrace = () => { throw Error("format"); };
  if (workerData === "stack") Object.defineProperty(err,"stack",{get(){throw Error("stack");}});
  if (workerData === "custom") err.stack = "worker trace";
  throw err;
}

for (const kind of ["format","stack","custom"]) {
  const [err,exit] = await new Promise(resolve => {
    const w = new Worker(new URL(import.meta.url),{workerData:kind});
    let failure;
    w.on("error",e => { failure = e; });
    w.once("exit",code => resolve([failure,code]));
  });
  assert.equal(exit,1);
  assert(err instanceof TypeError);
  assert.equal(err.name,"TaskError");
  assert.equal(err.message,"task failed");
  assert.equal(err.code,"E_TASK");
  assert.deepEqual(Object.keys(err),["name","code"]);
  assert.equal(err.status,503);
  assert.equal(Object.getOwnPropertyDescriptor(err,"status").writable,false);
  assert.equal(err.extra.attempt,2);
  assert.equal("bad" in err,false);
  assert.equal(err.stack,kind === "custom" ? "worker trace" : undefined);
  assert(err.cause instanceof Error);
  assert.equal(err.cause.code,"ENOENT");
  assert.equal(err.cause.path,"./missing-worker-entry");
  assert.equal(err.cause.syscall,"stat");
}
console.log("reported");"#,
        "reported\n",
    );
}

#[cfg(feature = "workers")]
#[test]
fn file_handle_round_trip_keeps_the_open_file_and_position() {
    check_source(
        "move.mjs",
        r#"import assert from "node:assert/strict";
import {open, mkdtempDisposable, rename, writeFile} from "node:fs/promises";
import {tmpdir} from "node:os";
import {join} from "node:path";
import {once} from "node:events";
import {Worker, isMainThread, workerData, parentPort, MessageChannel, receiveMessageOnPort} from "node:worker_threads";

if (isMainThread) {
  await using dir = await mkdtempDisposable(join(tmpdir(),"ibex-transfer-"));
  const path = join(dir.path, "data");
  await writeFile(path,"abcdef");
  const original = await open(path,"r+");
  await rename(path, path + ".moved");
  await writeFile(path,"replacement");
  const {port1, port2} = new MessageChannel();
  const error = {name:"DataCloneError", code:25};
  assert.throws(() => port1.postMessage(original),error);
  let pending;
  const message = {original, get next() {
    pending = original.read(Buffer.alloc(1));
    return 1;
  }};
  assert.throws(() => port1.postMessage(message,[original]),error);
  assert.equal((await pending).buffer.toString(),"a");
  const worker = new Worker(new URL(import.meta.url),{
    workerData:{file:original,again:original}, transferList:[original]
  });
  const exit = once(worker,"exit");
  assert.equal(original.fd,-1);
  await assert.rejects(original.read(),{code:"EBADF",syscall:"read"});
  await original.close();
  const [returned] = await once(worker,"message");
  assert.deepEqual(await exit,[0]);
  port1.postMessage([returned,returned],[returned]);
  const {message:[received,alias]} = receiveMessageOnPort(port2);
  assert.equal(returned.fd,-1);
  assert.equal(received,alias);
  assert.equal(await received.readFile("utf8"),"def");
  await received.close();
  port1.close();
  port2.close();
  console.log("ok");
} else {
  const {file,again} = workerData;
  assert.equal(file,again);
  assert.equal((await file.read(Buffer.alloc(2))).buffer.toString(),"bc");
  parentPort.postMessage(file,[file]);
  assert.equal(file.fd,-1);
}
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#44-child-processes — launches from worker threads
// must handle ordinary stdio and the worker's own HTTP client.
#[cfg(feature = "web-fetch")]
#[cfg(feature = "workers")]
#[test]
fn worker_pipes_http_response_to_child() {
    check_source(
        "network.mjs",
        r#"import assert from "node:assert/strict";
import {once} from "node:events";
import {createServer,get} from "node:http";
import {Worker,isMainThread,parentPort,workerData} from "node:worker_threads";
import {spawn} from "node:child_process";
const guard = setTimeout(()=>assert.fail("worker HTTP or child stalled"),15000);
if (isMainThread) {
  const server = createServer((req,res)=>res.end("from parent"));
  server.listen(0,"127.0.0.1");
  await once(server,"listening");
  const worker = new Worker(new URL(import.meta.url),{workerData:server.address().port});
  const reply = once(worker,"message"), exit = once(worker,"exit");
  assert.deepEqual(await reply,["from parent!"]);
  assert.deepEqual(await exit,[0]);
  server.close();
  console.log("worker");
} else {
  const req = get({host:"127.0.0.1",port:workerData,path:"/",agent:false});
  const [response] = await once(req,"response");
  const child = spawn(process.execPath,["--allow-all","-e",
    'let s=""; process.stdin.on("data",c=>s+=c); process.stdin.on("end",()=>process.stdout.write(s+"!"));'
  ],{stdio:["pipe","pipe","inherit"]});
  const closed = once(child,"close");
  let output = "";
  child.stdout.on("data",chunk=>output+=chunk);
  response.pipe(child.stdin);
  const [code] = await closed;
  assert.equal(code,0);
  parentPort.postMessage(output);
}
clearTimeout(guard);"#,
        "worker\n",
    );
}

#[test]
fn broadcast_channels_clone_once_and_share_the_synchronous_inbox() {
    check_both(
        "broadcast.mjs",
        r#"import assert from "node:assert/strict";
import {BroadcastChannel, receiveMessageOnPort as read} from "node:worker_threads";
assert.equal(globalThis.BroadcastChannel, BroadcastChannel);
const guard = setTimeout(()=>process.exit(2),10000);
const name = "work\0items";
const [a,b,c] = Array.from({length:3},()=>new BroadcastChannel(name));
const alias = new BroadcastChannel("work").unref();
const other = new BroadcastChannel("other").unref();
assert.equal(a.name,name);
assert.ok(b instanceof EventTarget);
const {port1,port2} = new MessageChannel();
let lookups = 0;
const ports = {get [Symbol.iterator]() { lookups++; return function*(){ yield port2; }; }};
const event = new MessageEvent("message",{data:undefined,source:port1,ports});
assert.equal(event.data,null);
assert.equal(event.source,port1);
assert.equal(event.ports[0],port2);
assert.ok(Object.isFrozen(event.ports));
assert.equal(lookups,1);
assert.throws(()=>new MessageEvent("message",{ports:[{}]}),TypeError);
port1.close();
port2.close();
const received = [];
let reads = 0;
const bytes = new Uint8Array([42]);
const message = {get bytes(){ reads++; return bytes; }};
message.self = message;
assert.throws(()=>a.postMessage(Symbol()),{name:"DataCloneError"});
a.postMessage(message);
bytes.fill(0);
assert.equal(reads,1);
const first = read(b).message;
assert.equal(first.self,first);
assert.equal(first.bytes[0],42);
first.bytes.fill(1);
assert.equal(read(a),undefined);
assert.equal(read(b),undefined);
assert.equal(read(alias).message.bytes[0],42);
alias.close();
assert.equal(read(other),undefined);
c.onmessage = function(event) {
  assert.ok(event instanceof MessageEvent);
  assert.equal(event.target,this);
  assert.equal(event.data.bytes[0],42);
  received.push("c");
  c.close();
  assert.throws(()=>c.postMessage(0),{name:"InvalidStateError"});
  assert.deepEqual(received,["b","c"]);
  clearTimeout(guard);
  console.log("cloned");
};
b.addEventListener("message",event=>{
  assert.equal(event.data,"second");
  received.push("b");
  b.close();
},{once:true});
a.postMessage("second");
a.close();"#,
        "cloned\n",
    );
}

#[test]
fn broadcast_reference_and_event_listener_exceptions() {
    check_both(
        "errors.cjs",
        r#"const sender = new BroadcastChannel("unref").unref();
const receiver = new BroadcastChannel("unref").unref();
process.on("uncaughtException",(err,origin)=>console.log(origin,err.message));
process.once("beforeExit",()=>{
  console.log("ref");
  receiver.ref();
  setTimeout(()=>process.exit(2),10000).unref();
});
receiver.addEventListener("message",()=>{ throw new Error("sync"); });
receiver.onmessage = async ()=>{ throw new Error("async"); };
receiver.addEventListener("message",event=>{
  console.log(event.data);
  receiver.close();
});
sender.postMessage("last");"#,
        "ref\nlast\nuncaughtException sync\nuncaughtException async\n",
    );
}

#[cfg(feature = "workers")]
#[test]
fn nested_workers_exchange_broadcasts_and_shared_memory() {
    check_source(
        "nested.mjs",
        r#"import assert from "node:assert/strict";
import {once} from "node:events";
import {Worker, workerData} from "node:worker_threads";
const guard = setTimeout(()=>process.exit(2),10000);
const role = workerData || 0;
const bus = new BroadcastChannel("tasks");
if (role < 2) {
  const ready = once(bus,"message");
  const child = new Worker(new URL(import.meta.url),{workerData:role+1});
  const done = once(child,"exit");
  const [event] = await ready;
  assert.equal(event.data.name,"ready");
  if (role === 0) {
    const next = once(bus,"message");
    bus.postMessage("start");
    assert.equal((await next)[0].data,"done");
    assert.equal(Atomics.load(event.data.words,0),42);
  }
  assert.deepEqual(await done,[0]);
  if (!role) console.log("joined");
} else {
  const words = new Int32Array(new SharedArrayBuffer(4));
  const start = once(bus,"message");
  bus.postMessage({name:"ready",words});
  assert.equal((await start)[0].data,"start");
  Atomics.store(words,0,42);
  bus.postMessage("done");
}
bus.close();
clearTimeout(guard);"#,
        "joined\n",
    );
}

#[test]
fn queued_ports_move_between_owners_and_share_one_inbox() {
    check_both(
        "inbox.mjs",
        r#"import assert from "node:assert/strict";
import {MessageChannel,MessagePort,markAsUntransferable,isMarkedAsUntransferable,
  markAsUncloneable,receiveMessageOnPort} from "node:worker_threads";
import {BlockList} from "node:net";
assert.equal(globalThis.MessagePort, MessagePort);
assert.equal(globalThis.MessageChannel, MessageChannel);
const {port1:a,port2:b} = new MessageChannel();
const {port1:c,port2:d} = new MessageChannel();
const guard = setTimeout(()=>process.exit(2),10000);
const marked = {}, bytes = new Uint8Array([4,2]), blocked = new ArrayBuffer(1);
markAsUntransferable(blocked);
assert(isMarkedAsUntransferable(blocked));
markAsUncloneable(marked);
assert.throws(()=>a.postMessage({marked},[c]),{name:"DataCloneError"});
assert.throws(()=>a.postMessage(0,[bytes.buffer,blocked]),{name:"DataCloneError"});
assert.equal(bytes.byteLength,2);
d.postMessage("already queued");
const rules = new BlockList();
rules.addAddress("127.0.0.1");
const obj = {c,bytes,rules};
obj.self = obj;
a.postMessage(obj,[c,bytes.buffer]);
assert.equal(bytes.byteLength,0);
a.postMessage("next");
const dst = structuredClone(b,{transfer:[b]});
assert.throws(()=>a.postMessage(c,[c]),{name:"DataCloneError"});
dst.onmessage = ({data,ports})=>{
  assert.equal(data.self,data);
  assert.equal(data.c,ports[0]);
  assert.deepEqual([...data.bytes],[4,2]);
  assert.ok(data.rules.check("127.0.0.1"));
  assert.equal(receiveMessageOnPort(data.c).message,"already queued");
  assert.equal(receiveMessageOnPort(dst).message,"next");
  assert.equal(receiveMessageOnPort(dst),undefined);
  data.c.close();
  d.close();
  a.close();
  dst.close();
  clearTimeout(guard);
  console.log("delivered");
};"#,
        "delivered\n",
    );
}

#[test]
fn snapshot_restores_port_operations_but_rejects_live_inboxes() {
    let dir = TempDir::new("port_snapshot");
    let file = dir.path().join("entry.mjs");
    let exe = dir.path().join("snap");
    let build = |script| {
        std::fs::write(&file, script).unwrap();
        crate::compat::trusted(Command::new(ibex_bin()))
            .args(["build", "--snapshot", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
            .arg(&file).arg("-o").arg(&exe).output().unwrap()
    };
    let rejected = build(r#"const pair = new MessageChannel();
pair.port1.postMessage("pending");
export function main() { console.log(pair.port2.hasRef()); }"#);
    assert!(!rejected.status.success(), "{rejected:?}");
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("open MessagePort"), "{rejected:?}");
    let rejected = build(r#"const bus = new BroadcastChannel("live").unref();
export function main() { bus.close(); }"#);
    assert!(!rejected.status.success(), "{rejected:?}");
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("open MessagePort"), "{rejected:?}");
    let ready = build(r#"import {BroadcastChannel,MessageChannel,receiveMessageOnPort} from "node:worker_threads";
export function main() {
  const a = new BroadcastChannel("restored");
  const b = new BroadcastChannel("restored");
  const {port1,port2} = new MessageChannel();
  a.postMessage(42);
  port1.postMessage(receiveMessageOnPort(b).message);
  a.close();
  b.close();
  console.log(receiveMessageOnPort(port2).message);
  port1.close();
  port2.close();
}"#);
    assert!(ready.status.success(), "{ready:?}");
    let out = Command::new(exe).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout,b"42\n");
}

#[test]
fn port_ownership_and_async_hooks() {
    check_both(
        "channel.mjs",
        r#"import assert from "node:assert/strict";
import {createHook,executionAsyncResource} from "node:async_hooks";
import {inspect} from "node:util";
import {MessageChannel, MessagePort} from "node:worker_threads";
assert.throws(()=>MessageChannel(),{code:"ERR_CONSTRUCT_CALL_REQUIRED"});
for (const create of [()=>MessagePort(),()=>new MessagePort()])
  assert.throws(create,{code:"ERR_CONSTRUCT_CALL_INVALID"});
const ports = [];
const hook = createHook({init(id,type,trigger,port) {
  if (type !== "MESSAGEPORT") return;
  assert.match(inspect(port),/active: true, refed: false/);
  ports.push(port);
}}).enable();
const {port1,port2} = new MessageChannel();
assert.equal(ports.length,2);
assert.ok(ports.includes(port1) && ports.includes(port2));
assert.equal(port1.constructor,MessagePort);
assert.throws(()=>port1.postMessage(1,[port1]),{name:"DataCloneError"});
port2.onmessage = e => {
  assert.equal(executionAsyncResource(),port2);
  assert.equal(e.data,42);
  hook.disable();
  port1.close();
  const abandoned = new ArrayBuffer(5);
  port1.postMessage(null,[abandoned]);
  assert.equal(abandoned.byteLength,0);
  port2.close();
  console.log("ports");
};
assert.ok(process.getActiveResourcesInfo().includes("MessagePort"));
port1.postMessage(42);"#,
        "ports\n",
    );
}

#[cfg(feature = "web-fetch")]
#[cfg(feature = "workers")]
#[test]
fn transfer_web_pipeline_to_worker() {
    check_source(
        "pipeline.mjs",
        r#"import assert from "node:assert/strict";
import {once} from "node:events";
import {Worker} from "node:worker_threads";
const guard = setTimeout(()=>assert.fail("pending pipeline"),15000);
const seen = [];
let n = 0, finish;
const done = new Promise(resolve => finish = resolve);
const input = new ReadableStream({
  pull(c) {
    if (n === 16) c.close();
    else c.enqueue(new Uint8Array([0,n++,0]).subarray(1,2));
  }
});
const map = new TransformStream({
  transform(bytes,c) { c.enqueue(3*bytes[0]); }
});
const output = new WritableStream({write(n){seen.push(n);},close(){finish();}});
const w = new Worker('const {parentPort,workerData} = require("node:worker_threads");'+
  'parentPort.once("message",async ({map,output}) => {'+
  '  await workerData.pipeThrough(map).pipeTo(output);'+
  '  parentPort.postMessage("done");'+
  '});',{eval:true,workerData:input,transferList:[input]});
const reply = once(w,"message"), exit = once(w,"exit");
assert.ok(input.locked);
w.postMessage({map,output},[map,output]);
assert.ok(output.locked && map.readable.locked && map.writable.locked);
assert.equal((await reply)[0],"done");
await done;
assert.equal((await exit)[0],0);
assert.deepEqual(seen,Array.from({length:16},(_,i)=>3*i));
clearTimeout(guard);
console.log("pipeline");"#,
        "pipeline\n",
    );
}

#[cfg(feature = "web-fetch")]
#[test]
fn transferred_web_stream_demand_errors_and_cancel() {
    check_both(
        "pressure.mjs",
        r#"import assert from "node:assert/strict";
import {MessageChannel,receiveMessageOnPort} from "node:worker_threads";
const guard = setTimeout(()=>assert.fail("pending transfer"),15000);
const {port1,port2} = new MessageChannel();
function move(stream) {
  port1.postMessage([stream,stream],{transfer:[stream]});
  assert.ok(stream.locked);
  const {message:[first,second]} = receiveMessageOnPort(port2);
  assert.equal(first,second);
  return first;
}
let cancel, pulls = 0;
const cancelled = new Promise(resolve=>cancel=resolve);
const original = new ReadableStream({pull(c){c.enqueue(++pulls);},cancel},{highWaterMark:0});
const bytes = new ArrayBuffer(4);
assert.throws(()=>port1.postMessage({original,bad(){}},[bytes,original]),{name:"DataCloneError"});
assert.equal(bytes.byteLength,4);
assert.equal(original.locked,false);
const reader = move(original).getReader();
assert.equal((await reader.read()).value,1);
assert.ok(pulls<=2);
await reader.cancel({reason:"stop"});
assert.deepEqual(await cancelled,{reason:"stop"});
let unblock, finish;
const gate = new Promise(resolve=>unblock=resolve);
const finished = new Promise(resolve=>finish=resolve);
const received = [];
const sink = new WritableStream({write(x){ received.push(x); return gate; },close:finish});
const writer = move(sink).getWriter();
await writer.write(1);
await writer.write(2);
let accepted = false;
const third = writer.write(3).then(()=>accepted=true);
await new Promise(resolve=>setImmediate(resolve));
assert.deepEqual(received,[1]);
assert.equal(accepted,false);
unblock();
await third;
await writer.close();
await finished;
assert.deepEqual(received,[1,2,3]);
const source = move(new ReadableStream({start(c){c.error(new Error("broken"));}}));
await assert.rejects(source.getReader().read(),/broken/);
const failure = move(new WritableStream({write(){ throw new Error("rejected"); }})).getWriter();
await failure.write(1);
await assert.rejects(failure.closed,/rejected/);
const invalid = move(new ReadableStream({start(c){c.enqueue(()=>{});}}));
await assert.rejects(invalid.getReader().read(),{name:"DataCloneError"});
port1.close();
port2.close();
clearTimeout(guard);
console.log("pressure");"#,
        "pressure\n",
    );
}

// @ref LLP 0019.003#62-webassembly — both hosts interpret binary modules
// and keep separate memories when the code crosses a message port.
#[cfg(feature = "wasm")]
#[test]
fn webassembly_module_in_a_local_channel() {
    check_both(
        "parser.mjs",
        r#"import assert from "node:assert/strict";
import {MessageChannel,receiveMessageOnPort} from "node:worker_threads";
const src = Buffer.from("0061736d010000000503010001070701036d656d0200","hex");
const {module,instance} = await WebAssembly.instantiate(src);
const memory = new Uint8Array(instance.exports.mem.buffer);
memory[0] = 7;
const {port1,port2} = new MessageChannel();
assert.throws(()=>port1.postMessage(instance),{name:"DataCloneError"});
port1.postMessage(module);
const copy = receiveMessageOnPort(port2).message;
assert(copy instanceof WebAssembly.Module);
assert.notEqual(copy,module);
const other = new WebAssembly.Instance(copy);
assert.equal(new Uint8Array(other.exports.mem.buffer)[0],0);
assert.equal(memory[0],7);
port1.close();
port2.close();
console.log("independent");"#,
        "independent\n",
    );
}

// @ref LLP 0019.003#62-webassembly — share code, isolate the stores.
#[cfg(feature = "wasm")]
#[cfg(feature = "workers")]
#[test]
fn clone_module_into_independent_instances() {
    check_source(
        "module.mjs",
        r#"import assert from "node:assert/strict";
import {Worker,MessageChannel,receiveMessageOnPort} from "node:worker_threads";
import {once} from "node:events";
// (module (memory (export "mem") 1))
const src = Buffer.from("0061736d010000000503010001070701036d656d0200","hex");
const code = await WebAssembly.compile(src);
src.fill(0);
const instance = new WebAssembly.Instance(code);
const view = new Uint8Array(instance.exports.mem.buffer);
view[0] = 42;
function check(other) {
  assert.ok(other instanceof WebAssembly.Module);
  assert.notEqual(code,other);
  assert.deepEqual(WebAssembly.Module.exports(other),WebAssembly.Module.exports(code));
  assert.equal(new Uint8Array(new WebAssembly.Instance(other).exports.mem.buffer)[0],0);
}
check(structuredClone(code));
const {port1,port2} = new MessageChannel();
assert.throws(()=>port1.postMessage(instance),{name:"DataCloneError"});
assert.throws(()=>port1.postMessage(instance.exports.mem),{name:"DataCloneError"});
port1.postMessage(code);
check(receiveMessageOnPort(port2).message);
port1.close();port2.close();
const w = new Worker('const {parentPort,workerData}=require("node:worker_threads");'+
  'const view=new Uint8Array(new WebAssembly.Instance(workerData).exports.mem.buffer);'+
  'view[0]=7;parentPort.once("message",m=>parentPort.postMessage([workerData,m,m,view[0]]));',
  {eval:true,workerData:code});
const reply = once(w,"message");
w.postMessage(code);
const [[initial,a,b,n]] = await reply;
assert.equal(a,b);
assert.equal(n,7);
check(initial);
check(a);
assert.equal(view[0],42);
console.log("module");"#,
        "module\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — concurrent waiters see one exit before cleanup.
#[cfg(feature = "workers")]
#[test]
fn worker_exit_releases_listeners_after_delivery() {
    check_source(
        "quit.mjs",
        r#"import assert from 'node:assert/strict';
import {once} from 'node:events';
import {Worker, isMainThread, parentPort, workerData} from 'node:worker_threads';
if (!isMainThread) {
  if (workerData === 'stop') {
    parentPort.postMessage('ready');
    setInterval(()=>{},1000);
  } else if (workerData === 'error') throw new Error('deliberate');
} else {
  for (const mode of ['stop','error','done']) {
    const w = new Worker(new URL(import.meta.url), {workerData:mode});
    const status = [], errors = [];
    w.on('exit',code => status.push(code));
    w.on('message',()=>{});
    w.on('error',err => errors.push(err.message));
    const exit = new Promise(resolve => w.once('exit',resolve));
    if (mode === 'stop') {
      await once(w,'message');
      assert.deepEqual(await Promise.all([w.terminate(),w.terminate()]),[1,1]);
    }
    const code = await exit;
    assert.deepEqual(status,[mode === 'done' ? 0 : 1]);
    assert.equal(code,status[0]);
    assert.deepEqual(errors,mode === 'error' ? ['deliberate'] : []);
    assert.equal(await w.terminate(),undefined);
    assert.deepEqual(w.eventNames(),[]);
  }
  console.log('ok');
}"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#47-node-and-web-streams — a silent close must still release the bridge.
#[cfg(feature = "web-fetch")]
#[test]
fn cancelled_adapters_release_observers_after_async_destroy() {
    check_both(
        "cancel.mjs",
        r#"import assert from 'node:assert/strict';
import {getEventListeners} from 'node:events';
import {Readable,Writable} from 'node:stream';
for (const reason of [undefined,new Error('stop')]) {
  const {signal} = new AbortController();
  const destroyed = [];
  const opts = {signal,emitClose:false,destroy(err,done) {
    setImmediate(() => { destroyed.push(err); done(err); });
  }};
  const r = new Readable({...opts,read(){}});
  const w = new Writable({...opts,write(b,e,cb){cb()}});
  for (const s of [r,w]) s.on('close',()=>assert.fail('public close'));
  await Promise.all([Readable.toWeb(r).cancel(reason),Writable.toWeb(w).abort(reason)]);
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(destroyed,[reason ?? null,reason ?? null]);
  assert.equal(getEventListeners(signal,'abort').length,0);
  for (const s of [r,w]) {
    assert.ok(s.closed);
    assert.deepEqual(s.eventNames(),['close']);
    assert.equal(s.listenerCount('close'),1);
  }
}
console.log('ok');"#,
        "ok\n",
    );
}
