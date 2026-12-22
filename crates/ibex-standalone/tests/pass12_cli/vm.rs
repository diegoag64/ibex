//! @ref LLP 0019.003#63-script-contexts — trusted file execution only.
use super::{Command, TempDir, ibex_bin};

fn check(name: &str, script: &str, stress: bool) {
    let dir = TempDir::new("vm_context");
    std::fs::write(dir.path().join(name), script).unwrap();
    let mut cmd = crate::compat::trusted(Command::new(ibex_bin()));
    if stress {
        cmd.env("IBEX_GC_STRESS", "1");
    }
    let output = cmd.current_dir(dir.path()).arg(name).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok\n");
}

// @ref LLP 0019.003#35-large-argument-lists — generated routers capture
// hundreds of parameters, then invoke the matcher after its factory returns.
#[test]
fn compiled_factories_keep_large_parameter_lists() {
    check("factory.cjs", r#"
const assert = require("node:assert/strict");
const vm = require("node:vm");
const names = Array.from({length:300}, (_,i) => "p"+i);
const values = names.map((_,i) => ({i}));
const body = "return () => [" + names.join(",") + "]";
for (const fn of [new Function(...names, body), vm.compileFunction(body, names)]) {
  assert.deepEqual(Object.getOwnPropertyDescriptor(fn, "length"), {
    value:300, writable:false, enumerable:false, configurable:true
  });
  const matched = fn(...values)();
  assert.equal(matched.length, values.length);
  for (let i=0; i<matched.length; i++) assert.equal(matched[i], values[i]);
  assert.equal(fn(1)()[299], undefined);
  assert.equal(fn.bind(null, 1, 2).length, 298);
}
const read = new Function(...names, "x=p299", "...rest",
  "return [arguments.length, p0, p255, x, rest]");
assert.equal(read.length, 300);
assert.deepEqual(read(1), [1, 1, undefined, undefined, []]);
assert.deepEqual(read(...values, undefined, 4, 5), [303, values[0], values[255], values[299], [4,5]]);
console.log("ok");
"#, true);
}

#[test]
fn recursive_spread_calls_throw_without_losing_the_caller() {
    check("recursion.cjs", r#"
const assert = require("node:assert/strict");
function recurse(...args) { return recurse(...args); }
for (const n of [0, 3, 16, 17, 300]) {
  const args = Array.from({length:n}, (_,i) => i);
  assert.throws(() => recurse(...args), RangeError);
  assert.equal(((...values) => values.length)(...args), n);
}
console.log("ok");
"#, false);
}

// @ref LLP 0019.003#6-source-loader — match strict writes without
// allowing changes to the intrinsic or to frozen application data.
#[test]
fn sloppy_assignments_shadow_frozen_intrinsics_on_mutable_instances() {
    check("shadow.cjs", r#"
const assert = require("node:assert/strict");
const err = new TypeError();
err.name = "TaskError";
assert.equal(err.name,"TaskError");
assert.equal(Object.hasOwn(err,"name"),true);
const derived = Object.create(Error.prototype);
assert.equal(Reflect.set(derived,"message","owned"),true);
assert.equal(derived.message,"owned");
assert.equal(Reflect.set(Error.prototype,"message","overwritten"),false);
assert.equal(Error.prototype.message,"");
assert.equal(Reflect.set(derived,"name","bad",Error.prototype),false);
assert.equal(Reflect.set(Object.preventExtensions(new Error()),"name","bad"),false);
assert.equal(Reflect.set(Object.freeze(err),"name","bad"),false);
assert.equal(err.name,"TaskError");
const locked = Object.create(Object.freeze({name:"locked"}));
locked.name = "bad";
assert.equal(Reflect.set(locked,"name","bad"),false);
assert.equal(locked.name,"locked");
const setter = Object.create({set name(value){this.received = value;}});
setter.name = "received";
assert.equal(setter.received,"received");
assert.equal(Object.hasOwn(setter,"name"),false);
console.log("ok");
"#, true);
}

// @ref LLP 0019.003#63-script-contexts — inherited getters on a class
// instance and on the window use different receivers.
#[test]
fn sandbox_inheritance_and_window_prototypes_are_independent() {
    check("inherited.cjs", r#"
const vm = require('node:vm'), assert = require('node:assert/strict');
const mark = Symbol('private');
let reads = 0;
class Page {
  constructor() { this[mark] = 4; }
  get count() { assert.equal(this,box); reads++; return this[mark]; }
  set count(n) { assert.equal(this,box); this[mark] = n; }
  read() { assert.equal(this,view); return this[mark]; }
}
const box = vm.createContext(new Page());
const run = code => vm.runInContext(code,box);
const view = run('this');
assert.equal(run('Object.hasOwn(this,"count")'),false);
assert.equal(reads,0);
assert.equal(run('count'),4);
assert.equal(reads,1);
assert.equal(run('this.count = 42; this.read()'),42);
assert.equal(box[mark],42);
assert.equal(run('"read" in this'),false);
assert.equal(Object.hasOwn(box,'count'),false);
assert.equal(view.read,Page.prototype.read);
const other = { get count(){ return 99 }, get title(){ return this === view ? 'ok' : 'other' } };
Object.setPrototypeOf(view,other);
assert.equal(Object.getPrototypeOf(view),other);
assert.equal(run('title'), 'ok');
assert.equal(run('count'),42);
assert.equal(run('"count" in this'),true);
assert.equal(Object.getPrototypeOf(box),Page.prototype);
Object.setPrototypeOf(box,{count:7});
assert.equal(run('count'),7);
assert.equal(run('typeof read'),'undefined');
assert.equal(run('title'),'ok');
console.log('ok');
"#, true);
}

// @ref LLP 0019.003#63-script-contexts — a DOM installs its event target
// after creating the context. Script handlers can run in later host calls.
#[test]
fn context_window_dispatches_through_a_live_prototype() {
    check("window.cjs", r#"
const vm = require('node:vm'), assert = require('node:assert/strict');
const box = vm.createContext({});
const view = vm.runInContext('this',box);
const callbacks = new Map();
const proto = {
  on(name,fn) { callbacks.set(name,fn); },
  emit(name,event) { callbacks.get(name)(event); }
};
Object.setPrototypeOf(box,proto);
Object.setPrototypeOf(view,proto);
const script = new vm.Script(`
  Object.defineProperty(Object.prototype,2,{value:11});
  on('click',event => { this.total = (this.total || 0) + event.value; });
  emit('click',{value:12});
`);
script.runInContext(box);
assert.equal(box.total,12);
view.emit('click',{value:30});
assert.equal(view.total,42);
assert.equal(Object.hasOwn(box,'on'),false);
proto.extra = () => 9;
assert.equal(vm.runInContext('extra()',box),9);
delete proto.extra;
assert.equal(vm.runInContext('typeof extra',box),'undefined');
assert.throws(() => vm.runInContext('missing',box), {name:'ReferenceError'});
console.log('ok');
"#, true);
}

// @ref LLP 0019.003#45-worker-threads — the same inbox survives both
// moves. Decode in the final realm and preserve aliases on the reply.
#[test]
fn moved_ports_keep_the_queue_and_clone_in_the_destination() {
    check("ports.mjs", r#"
import assert from "node:assert/strict";
import {createContext,runInContext} from "node:vm";
import {MessageChannel,MessagePort,moveMessagePortToContext as move,receiveMessageOnPort as read} from "node:worker_threads";
const {port1,port2} = new MessageChannel();
const first = createContext(), ctx = createContext({assert,MessagePort},{codeGeneration:{strings:false}});
assert.throws(() => move(port1,{}),{code:"ERR_INVALID_ARG_TYPE"});
assert.throws(() => move({},first),{code:"ERR_INVALID_ARG_TYPE"});
port2.postMessage({n:1});
port2.postMessage({n:2});
const temp = move(port1,first);
assert.equal(read(temp).message.n,1);
const p = ctx.port = move(temp,ctx);
temp.close();
port1.close();
assert.equal(p.hasRef(),true);
p.unref();
assert.equal(p.hasRef(),false);
p.ref();
ctx.sync = read(p).message;
assert.equal(read(p),undefined);
const other = new MessageChannel();
const bytes = Uint8Array.of(1,2,3,4);
const data = {view:bytes.subarray(1,3),buf:bytes.buffer,other:other.port1};
data.map = new Map([[data,data.view]]);
port2.postMessage(data,[other.port1,bytes.buffer]);
assert.equal(bytes.byteLength,0);
runInContext(`
  assert.equal(sync.n,2);
  assert.ok(sync instanceof Object);
  assert.equal(typeof port.on, "undefined");
  assert.equal(port.onmessage,undefined);
  assert.equal(port instanceof MessagePort,false);
  assert.ok(port.postMessage instanceof Function);
  try { port.postMessage(globalThis); assert.fail(); }
  catch (e) { assert.ok(e instanceof Error && e.constructor.name === "DOMException" && e.code === 25); }
  port.onmessage = function(event) {
    const {data,ports} = event;
    assert.ok(this === port && event.target === port && event.type === "message");
    assert.ok(data instanceof Object && data.map instanceof Map && ports instanceof Array);
    assert.ok(data.other === ports[0] && data.other.constructor === port.constructor);
    assert.ok(data.map.get(data) === data.view && data.view.buffer === data.buf);
    assert.equal(data.view.byteOffset,1);
    try { port.postMessage(data,[data.buf,data.buf]); assert.fail(); }
    catch (e) { assert.equal(e.name,"DataCloneError"); }
    assert.equal(data.view.length,2);
    port.postMessage(data,{transfer:[data.other,data.buf]});
    assert.equal(data.buf.byteLength,0);
  };
  port.start();
`,ctx);
port2.once("message",copy => {
  assert.equal(copy.map.get(copy),copy.view);
  assert.equal(copy.view.buffer,copy.buf);
  assert.equal(copy.view.byteOffset,1);
  assert.deepEqual([...copy.view],[2,3]);
  assert.ok(copy.other instanceof MessagePort);
  copy.other.postMessage(42);
  assert.equal(read(other.port2).message,42);
  copy.other.close();
  other.port2.close();
  port2.close();
  p.close();
  console.log("ok");
});
"#, true);
}

#[test]
fn context_rejects_host_files_without_losing_the_next_message() {
    check("file.cjs", r#"
const assert = require("node:assert/strict");
const {MessageChannel,moveMessagePortToContext:move} = require("worker_threads");
const {createContext} = require("vm");
const {port1,port2} = new MessageChannel();
const p = move(port2,createContext());
let rejected = false;
p.onmessageerror = event => {
  assert.equal(event.type,"messageerror");
  assert.equal(event.data.code,"ERR_MESSAGE_TARGET_CONTEXT_UNAVAILABLE");
  assert.equal(event.ports.length,0);
  rejected = true;
};
p.onmessage = event => {
  assert.equal(rejected,true);
  assert.equal(event.data,"next");
  port1.close();
  assert.throws(() => move(port1,{}),{code:"ERR_CLOSED_MESSAGE_PORT"});
  p.close();
  console.log("ok");
};
p.start();
require("node:fs/promises").open(__filename).then(file => {
  port1.postMessage(file,[file]);
  assert.equal(file.fd,-1);
  port1.postMessage("next");
});
"#, false);
}

// @ref LLP 0019.003#63-script-contexts — live references and native
// copies have different lifetimes when a graph leaves its owning context.
#[test]
fn context_comparisons_use_the_owners_collection_slots() {
    check("case.cjs", r#"
const assert = require('node:assert/strict');
const {types,isDeepStrictEqual} = require('node:util');
const vm = require('node:vm');
const ctx = vm.createContext({});
const graph = vm.runInContext(`
  const key = {id:7}, map = new Map(), set = new Set([key,map]);
  map.set(key,set);
  map.set("self",map);
  const list = [key,map,set];
  list.push(list);
  ({key,map,set,list})
`,ctx);
assert.equal(types.isProxy(graph),false);
assert.equal(types.isMap(graph.map),true);
assert.equal(types.isSet(graph.set),true);
assert.equal(types.isMapIterator(graph.map.values()),true);
assert.equal(types.isSetIterator(graph.set.entries()),true);
assert.equal(types.isWeakSet(vm.runInContext("new WeakSet()",ctx)),true);
assert.equal(types.isWeakMap(vm.runInContext("new WeakMap()",ctx)),true);
assert.equal(types.isPromise(vm.runInContext("Promise.resolve(1)",ctx)),true);
const asyncGen = vm.runInContext("async function* produce(){ yield 1 };produce",ctx);
assert(types.isAsyncFunction(asyncGen) && types.isGeneratorFunction(asyncGen));
const iter = asyncGen();
assert(types.isGeneratorObject(iter));
assert(!types.isProxy(iter));
assert(types.isArgumentsObject(vm.runInContext("(function(){return arguments})(0)",ctx)));
assert(types.isBoxedPrimitive(vm.runInContext("Object(12n)",ctx)));
assert(!types.isAsyncFunction(vm.runInContext("new Proxy(produce,{})",ctx)));
for (const [name,test] of [["Date",types.isDate],["RegExp",types.isRegExp]]) {
  assert(!test(vm.runInContext("Object.create(" + name + ".prototype)",ctx)));
}
const date = vm.runInContext("Object.setPrototypeOf(new Date(123),null)",ctx);
const regex = vm.runInContext("Object.setPrototypeOf(/hello/gi,null)",ctx);
assert(types.isDate(date) && Date.prototype.getTime.call(date) === 123);
assert(types.isRegExp(regex));
const read = key => Object.getOwnPropertyDescriptor(RegExp.prototype,key).get.call(regex);
assert(read("source") === "hello" && read("global") && read("ignoreCase"));
const localDate = Object.setPrototypeOf(new Date(456),null);
Object.defineProperty(localDate,"getTime",{get(){throw Error("getTime")}});
assert.equal(vm.runInNewContext("Date.prototype.getTime.call(d)",{d:localDate}),456);
const local = {id:7};
assert.equal(isDeepStrictEqual(graph.key,local),false);
assert.equal(isDeepStrictEqual(graph.key,local,true),true);
assert.equal(isDeepStrictEqual(graph.key,vm.runInContext("({id:7})",ctx)),true);
assert.equal(isDeepStrictEqual(graph.key,vm.runInNewContext("({id:7})")),false);
assert.partialDeepStrictEqual(graph.map,new Map([[local,new Set([local])]]));
assert.partialDeepStrictEqual(new Set([local,1]), vm.runInContext("new Set([{id:7}])",ctx));
assert.throws(() => assert.partialDeepStrictEqual(graph.map,new Map([[local,2]])),{code:"ERR_ASSERTION"});
assert.equal(isDeepStrictEqual(graph,structuredClone(graph),true),true);
assert.equal(graph.map.set("answer",42),graph.map);
assert.partialDeepStrictEqual(graph.map,new Map([["answer",42]]));
const proxy = vm.runInContext(`new Proxy(new Set(),{
  get(){throw Error("get")},getPrototypeOf(){throw Error("proto")},ownKeys(){throw Error("keys")}
})`,ctx);
assert.equal(types.isProxy(proxy),true);
assert.equal(types.isSet(proxy),false);
const revoked = vm.runInContext("const pair = Proxy.revocable([],{}); pair.revoke(); pair.proxy",ctx);
assert.ok(types.isProxy(revoked));
assert.throws(() => Array.isArray(revoked),{name:"TypeError"});
const fake = vm.runInContext("({ get [Symbol.toStringTag](){ throw Error('read') } })",ctx);
assert.equal(types.isMap(fake),false);
for (const bad of [proxy,vm.runInContext("new WeakMap()",ctx),graph.map.entries(),
                   vm.runInContext("Promise.resolve(42)",ctx),new Proxy(graph,{})])
  assert.throws(() => structuredClone(bad),{name:"DataCloneError"});
for (const source of ["Object(5)","Object(2n)","Object('text')","Object(true)"]) {
  const boxed = vm.runInContext(source,ctx);
  assert.equal(structuredClone(boxed).valueOf(),boxed.valueOf());
}
const {inspect} = require('node:util');
assert.equal(inspect(vm.runInContext("new Map([['n',42]])",ctx)), "Map(1) { 'n' => 42 }");
console.log("ok");
"#, true);
}

#[test]
fn context_native_copies_are_shared_only_within_one_clone() {
    check("copies.cjs", r#"
const assert = require("node:assert/strict");
const vm = require("node:vm");
const {serialize,deserialize} = require("node:v8");
const make = n => vm.runInNewContext(`
  const view = Uint8Array.of(${n}), date = new Date(${n}), re = /abc/g;
  ({view,date,re,again:[view,date,re],map:new Map([[view,date]]),inc(){view[0]++}})
`);
const a = make(7), b = make(5);
delete b.inc;
const inc = a.inc;
delete a.inc;
for (const clone of [structuredClone, value => deserialize(serialize(value))]) {
  const graph = {a, get nested(){ return clone(a); }, b, again:a};
  const first = clone(graph);
  assert.equal(first.a,first.again);
  assert.notEqual(first.a.view,first.b.view);
  assert.notEqual(first.a.view,first.nested.view);
  for (const x of [first.a,first.b,first.nested]) {
    assert.equal(x.view,x.again[0]);
    assert.equal(x.date,x.again[1]);
    assert.equal(x.re,x.again[2]);
    assert.equal(x.map.get(x.view),x.date);
  }
  const n = first.a.view[0];
  inc();
  assert.equal(clone(a).view[0],n+1);
  assert.equal(first.a.view[0],n);
}
console.log("ok");
"#, false);
}

#[cfg(feature = "workers")]
#[test]
fn context_graph_round_trips_through_worker_and_v8() {
    check("worker.cjs", r#"
const assert = require('node:assert/strict');
const {Worker} = require('node:worker_threads');
const vm = require('node:vm');
const graph = vm.runInNewContext(`
  const key = {name:"test"}, map = new Map(), set = new Set([map,key]);
  const list = [key,,set];
  list.push(list);
  map.set(key,set);
  map.set("cycle",map);
  Object.defineProperty(map, "entries", { get(){throw Error("entries")} });
  Object.defineProperty(set, Symbol.iterator, { get(){throw Error("iterator")} });
  ({key,map,set,list,get label(){return key.name}})
`);
function check(copy) {
  assert.notEqual(copy.key,graph.key);
  assert.equal(copy.map.get(copy.key),copy.set);
  assert.equal(copy.map.get("cycle"),copy.map);
  assert.ok(copy.set.has(copy.map));
  assert.ok(copy.set.has(copy.key));
  assert.equal(copy.list[0],copy.key);
  assert.equal(1 in copy.list,false);
  assert.equal(copy.list[2],copy.set);
  assert.equal(copy.list[3],copy.list);
  assert.equal(copy.label,"test");
}
check(structuredClone(graph));
const {serialize, deserialize} = require("node:v8");
check(deserialize(serialize(graph)));
const worker = new Worker(`
  const {parentPort,workerData} = require("node:worker_threads");
  parentPort.postMessage(workerData);
  parentPort.once("message",value => parentPort.postMessage(value));
`,{eval:true,workerData:graph});
let seen = 0;
worker.on("message",copy => { check(copy); seen++; });
worker.on("exit",code => {
  assert.equal(code,0);
  assert.equal(seen,2);
  console.log("ok");
});
worker.postMessage(graph);
"#, false);
}

// @ref LLP 0019.003#63-script-contexts — test runners map the raw
// locations in transformed scripts through their own source maps.
#[test]
fn async_call_sites_count_application_frames_and_report_generated_columns() {
    check("stack.cjs", r#"
const vm = require("node:vm");
const assert = require("node:assert/strict");
const util = require("node:util");
const original = Error.prepareStackTrace;
const limit = Error.stackTraceLimit;
Error.stackTraceLimit = 3;
Error.prepareStackTrace = (_,frames) => frames;
function sites() {
  const error = {};
  Error.captureStackTrace(error,sites);
  return [error.stack.map(s => s.getFunctionName()), util.getCallSites(4).slice(1).map(s => s.functionName)];
}
async function inner(){
  const before = sites();
  await Promise.resolve();
  const after = sites();
  return [before,after];
}
async function outer(){ return await inner(); }
function caller(){ return outer(); }
caller().then(([before,after]) => {
  for (const names of before) assert.deepEqual(names,["inner","outer","caller"]);
  for (const names of after) {
    assert.equal(names[0],"inner");
    assert.ok(names.every(s=>!s.startsWith("<async_")));
  }
  // A test runner supplies a transformed file, its own formatter and a
  // source map. Give that formatter the generated filename and column.
  const payload = {version:3,sources:["input.ts"],names:[],mappings:"AAUI"};
  const url = "data:application/json;base64,"+Buffer.from(JSON.stringify(payload)).toString("base64");
  const filename = "/app/build/suite.js";
  const prefix = "(function check(util) { return ";
  const script = new vm.Script(prefix+"util.getCallSites(1)[0] })\n//# sourceMappingURL="+url,
    {filename,lineOffset:4,columnOffset:-prefix.length});
  assert.equal(script.sourceMapURL,url);
  const site = script.runInThisContext()(util);
  assert.equal(site.scriptName,filename);
  assert.equal(site.lineNumber,5);
  assert.equal(site.columnNumber,6);
  const code = "(function fault(){ throw new Error('bad') })";
  const first = vm.runInThisContext(code+"\n//# sourceMappingURL="+url,{filename,lineOffset:3,columnOffset:8});
  let frame;
  try { first(); } catch (e) { frame = e.stack[0]; }
  assert.equal(frame.getFileName(),filename);
  assert.equal(frame.getLineNumber(),4);
  assert.equal(frame.getColumnNumber(),code.indexOf("new Error")+9);
  const other = vm.runInThisContext("\nnew Error('sample')",{filename,lineOffset:6,columnOffset:40});
  assert.equal(other.stack[0].getLineNumber(),8);
  assert.equal(other.stack[0].getColumnNumber(),1);
  Error.stackTraceLimit = limit;
  Error.prepareStackTrace = original;
  console.log("ok");
}).catch(e=>{ Error.prepareStackTrace=original; console.error(e);process.exitCode=1 });
"#, true);
}

#[test]
fn script_and_function_offsets_respect_source_directives() {
    check("origin.cjs", r#"
const vm = require("node:vm");
const assert = require("node:assert/strict");
const filename = "file.js";
const opts = {filename,lineOffset:3,columnOffset:7};
const src = "new Error('x')\n//# sourceURL=render.js\n//# sourceMappingURL=render.js.map";
const script = new vm.Script(src,opts);
assert.equal(script.sourceURL,"render.js");
assert.equal(script.sourceMapURL,"render.js.map");
assert.equal(new vm.Script("`\n//# sourceMappingURL=not-a-comment\n`").sourceMapURL,undefined);
assert.equal(new vm.Script("/*# sourceURL=block.js */").sourceURL,undefined);
const old = Error.prepareStackTrace;
Error.prepareStackTrace = (_,sites)=>sites[0];
for (let i=0; i<2; i++) {
  const frame = script.runInThisContext().stack;
  assert.equal(frame.getFileName(),filename);
  assert.equal(frame.getScriptNameOrSourceURL(),"render.js");
  assert.equal(frame.getLineNumber(),1);
  assert.equal(frame.getColumnNumber(),1);
}
const compiled = vm.compileFunction("return new Error('sample')",["x","y"],opts);
const first = compiled(1,2).stack;
assert.equal(first.getFileName(),filename);
assert.equal(first.getLineNumber(),4);
assert.equal(first.getColumnNumber(),15);
const second = vm.compileFunction("\nreturn new Error('sample')",[],opts)().stack;
assert.equal(second.getLineNumber(),5);
assert.equal(second.getColumnNumber(),8);
Error.prepareStackTrace = old;
assert.match(script.runInThisContext().stack,/render\.js:1:1/);
assert.match(vm.runInNewContext("new Error('x')",{},opts).stack,/file\.js:4:8/);
for (const key of ["lineOffset","columnOffset"]) {
  assert.throws(()=>new vm.Script("",{[key]:false}),{code:"ERR_INVALID_ARG_TYPE"});
  assert.throws(()=>vm.compileFunction("",[],{[key]:2**31}),{code:"ERR_OUT_OF_RANGE"});
  const sentinel = new Error(key);
  assert.throws(()=>vm.createScript("",{get [key](){throw sentinel}}),e=>e===sentinel);
}
console.log("ok");
"#, true);
}

#[test]
fn context_escapes_dynamic_regular_expressions() {
    check("expressions.cjs", r#"
const assert = require("node:assert/strict");
const vm = require("node:vm");
const escape = vm.runInNewContext("RegExp.escape");
assert.notEqual(escape,RegExp.escape);
assert.equal(escape("x.[5]"),"\\x78\\.\\[5\\]");
console.log("ok");
"#, false);
}

// @ref LLP 0019.003#63-script-contexts — the window object used by
// script-enabled DOM libraries is the global of the script realm.
#[cfg(all(feature = "workers", feature = "wasm"))]
#[test]
fn direct_global_and_context_compilation_policy() {
    check("direct.cjs", r#"
const vm = require("node:vm"), assert = require("node:assert/strict");
const direct = vm.constants.DONT_CONTEXTIFY;
const ctx = vm.createContext(direct);
assert.equal(vm.runInContext("this", ctx), ctx);
assert.deepEqual(Object.keys(ctx), []);
assert.notEqual(ctx.Array, Array);
ctx.record = {value:42};
ctx.read = () => ctx.record.value + 1;
assert.equal(vm.runInContext("record.value + read()", ctx), 85);
assert.equal(ctx.eval("record.value"), 42);
assert.equal(ctx.eval("typeof process + ',' + typeof require"), "undefined,undefined");
assert.equal(ctx.eval("typeof FinalizationRegistry + ',' + typeof SuppressedError + ',' + unescape('%41')"), "function,function,A");
assert.equal(ctx.eval("Atomics.add(new Int32Array(new SharedArrayBuffer(4)),0,1)"), 0);
const proto = {id:3};
Object.setPrototypeOf(ctx, proto);
assert.equal(Object.getPrototypeOf(ctx), proto);
assert.equal(vm.runInContext("globalThis.id", ctx), 3);
const key = Symbol("key");
ctx[key] = 42;
assert.equal(ctx[key], 42);
const policy = {strings:false, wasm:false};
const locked = vm.createContext(direct, {codeGeneration:policy});
assert.throws(() => locked.eval("2+2"), locked.EvalError);
assert.throws(() => locked.eval(7), locked.EvalError);
assert.throws(() => locked.Function("return true"));
const moduleSource = "new WebAssembly.Module(Uint8Array.of(0,97,115,109,1,0,0,0))";
vm.runInContext(moduleSource, ctx);
assert.throws(() => vm.runInContext(moduleSource, locked), locked.WebAssembly.CompileError);
assert.throws(() => vm.runInNewContext("eval('1')", {}, {contextCodeGeneration:policy}), {name:"EvalError"});
console.log("ok");
"#, true);
}

// @ref LLP 0019.003#63-script-contexts — an adapter can replace
// host bindings while the private serializer still uses the originals.
#[test]
fn file_host_can_install_window_bindings() {
    check("window.cjs", r#"
const vm = require("node:vm"), assert = require("node:assert/strict");
const win = vm.createContext(vm.constants.DONT_CONTEXTIFY);
const {serialize,deserialize} = require("node:v8");
const saved = Object.getOwnPropertyDescriptors(globalThis);
const keys = ["Event","EventTarget","URL","URLSearchParams","AbortSignal","DOMException","ArrayBuffer","Uint8Array","Float32Array"];
for (const k of keys) {
  assert.ok(saved[k].configurable && Object.isFrozen(saved[k].value), k);
  Object.defineProperty(globalThis,k,{get() {return win[k]},configurable:true});
}
assert.equal(deserialize(serialize(Buffer.from([1,2,3])))[0],1);
const url = require("node:url").pathToFileURL(__filename);
assert.equal(Object.getPrototypeOf(url),saved.URL.value.prototype);
assert.equal(Object.getPrototypeOf(url.searchParams),saved.URLSearchParams.value.prototype);
assert.equal(require("node:fs").existsSync(url),true);
const error = new saved.DOMException.value("reason","AbortError");
assert.equal(error.code,20);
assert.equal(Object.getPrototypeOf(error),saved.DOMException.value.prototype);
assert.equal(win.eval("new Uint8Array([42])[0]"),42);
assert.equal(new Uint8Array([42])[0],42);
for (const k of keys) Object.defineProperty(globalThis,k,saved[k]);
assert.equal(Buffer.from([1,2,3]).toString("hex"),"010203");
console.log("ok");
"#, false);
}

// @ref LLP 0019.003#63-script-contexts — framework loaders freeze the
// manifest returned by a script before caching it in the parent realm.
#[test]
fn context_freeze_and_seal_follow_the_owner() {
    check("integrity.cjs", r#"
const vm = require('node:vm'), assert = require('node:assert/strict');
const ctx = vm.createContext({record:{a:42}});
const item = vm.runInContext(`
  globalThis.manifest = {list:[1,2], name:"page", get fail(){throw Error("read")}};
  manifest[Symbol.for('route')] = "/";
  Object.freeze(record);
  manifest
`,ctx);
assert.ok(Object.isFrozen(ctx.record));
assert.equal(Object.freeze(item),item);
assert.equal(Object.freeze(item.list),item.list);
assert.equal(item[Symbol.for('route')],"/");
assert.ok(Object.isFrozen(item) && Object.isFrozen(item.list));
assert.ok(vm.runInContext("Object.isFrozen(manifest) && Object.isFrozen(manifest.list)",ctx));
assert.equal(Reflect.set(item,"name","other"),false);
assert.equal(Reflect.deleteProperty(item.list,"0"),false);
const entry = vm.runInContext("globalThis.entry = {x:1, y:2, z:3}",ctx);
Object.preventExtensions(entry);
assert.equal(vm.runInContext("Reflect.set(entry,'abc',4)",ctx),false);
assert.ok(delete entry.x);
assert.ok(vm.runInContext("delete entry.y",ctx));
assert.equal("y" in entry,false);
assert.deepEqual(Reflect.ownKeys(entry),["z"]);
assert.ok(vm.runInContext("Object.seal(entry)",ctx));
assert.ok(Object.isSealed(entry));
assert.equal(delete entry.z,false);
assert.equal(Reflect.set(entry,"z",99),true);
assert.equal(entry.z,99);
const own = vm.runInContext("Object.freeze({answer:42})",ctx);
assert.ok(Object.isFrozen(own));
assert.equal(own.answer,42);
console.log("ok");
"#, true);
}

// @ref LLP 0019.003#4-scheduling — the native callback runs without a
// JavaScript caller but must preserve the enclosing promise checkpoint.
#[test]
fn native_promise_handlers_can_run_generated_code_in_the_current_turn() {
    check("reaction.cjs", r#"
const assert = require("node:assert/strict");
globalThis.order = [];
const one = Promise.resolve("order.push('eval'); ({answer:42})").then(eval);
const two = Promise.resolve("throw new Error('caught')").then(eval).catch(e => e.message);
const three = Promise.resolve("return 9").then(Function).then(fn => fn());
Promise.resolve().then(() => order.push("sibling"));
Promise.all([one,two,three]).then(([obj,message,result]) => {
  assert.deepEqual(order, ["eval","sibling"]);
  assert.equal(obj.answer, 42);
  assert.equal(message, "caught");
  assert.equal(result, 9);
  setTimeout(() => {
    const order = [];
    Promise.resolve("42").then(eval).then(v => order.push(v));
    Promise.resolve().then(() => {
      order.push("peer");
      Promise.resolve().then(() => order.push("child"));
    });
    setImmediate(() => {
      assert.deepEqual(order, ["peer",42,"child"]);
      console.log("ok");
    });
  }, 1);
});
"#, true);
}

// @ref LLP 0019.003#6-source-loader — tools copy source and inject it
// into another module. The new copy must capture that module's bindings.
#[test]
fn commonjs_wrappers_preserve_source_and_use_the_new_scope() {
    check("text.cjs", r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const M = require('node:module');
const read = function read(key) { /* π */ return eval(key); };
const change = (src) => eval(src);
assert.equal(read.toString(),'function read(key) { /* π */ return eval(key); }');
assert.equal(change.toString(),'(src) => eval(src)');
assert.equal((function multi() { return eval(eval("'6*7'")); }).toString(),
             'function multi() { return eval(eval("\'6*7\'")); }');
const obj = { getKey(arg) { return eval(arg); } };
assert.equal(obj.getKey.toString(),'getKey(arg) { return eval(arg); }');
const after = () => 'end';
assert.equal(after.toString(),"() => 'end'");
const path = __dirname + '/counter.js';
fs.writeFileSync(path,"let amount = require('./amount'); exports.current = () => amount;");
fs.writeFileSync(__dirname + '/amount.js','module.exports=21;');
const original = M.wrapper;
const copy = new M(path,module);
const cached = require('./counter.js');
copy.require = function(id) {
  M.wrapper = original;
  assert.equal(this,copy);
  assert.equal(id,'./amount');
  return 4;
};
M.wrapper = [original[0] + 'var __ibex_link_source = null; ',
  'exports.read = ' + read + '; exports.change = ' + change + ';' + original[1]];
assert.equal(copy.load(path),undefined);
assert.equal(copy.loaded,true);
assert.equal(copy.filename,path);
assert.equal(copy.exports.read('amount'),4);
copy.exports.change('amount *= 3');
assert.equal(copy.exports.current(),12);
assert.equal(require(path),cached);
assert.equal(cached.current(),21);
assert.equal(cached.read,undefined);
assert.throws(()=>copy.load(path),{code:'ERR_INTERNAL_ASSERTION'});
console.log('ok');
"#, true);
}

#[test]
fn commonjs_wrappers_receive_hook_text_and_retry_after_failure() {
    check("hooks.cjs", r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const M = require('node:module');
const file = require('node:path').join(__dirname,'source.js');
fs.writeFileSync(file,"module.exports = 2;");
const saved = M.wrap, prefix = M.wrapper[0];
assert.equal(M.wrap('body'),prefix+'body'+M.wrapper[1]);
assert.equal(Object.keys(M).includes('wrap'),false);
M.wrapper[0] += 'module.exports=99; throw Error("retry");';
assert.throws(()=>require('./source.js'),/retry/);
const key = require.resolve(file);
assert.equal(key,file);
assert.equal(require.cache[key],undefined);
M.wrapper[0] = prefix;
const loaded = [];
M.wrap = function(body) {
  assert.equal(this,M);
  loaded.push(body);
  return saved('const left = 6; '+body);
};
const hook = M.registerHooks({load(url,ctx,next){
  if (url.endsWith('/source.js'))
    return {shortCircuit:true,format:'commonjs',source:'module.exports=left*7;'};
  return next(url,ctx);
}});
assert.equal(require(file),42);
assert.equal(require(file),42);
assert.deepEqual(loaded,['module.exports=left*7;']);
hook.deregister();
M.wrap = saved;
assert.equal(require.cache[key].exports,42);
delete require.cache[key];
assert.equal(require(file),2);
console.log('ok');
"#, true);
}

#[test]
fn eval_edits_preserve_input_line_and_utf16_column() {
    check("pos.cjs", r#"const {getCallSites}=require('node:util');
const text="🎵"; const a=eval('40'); const b=eval('a+2'); const first = getCallSites(1)[0];
function again(){ eval(
'42'
); return getCallSites(1)[0]; }
const pos=again();
const assert=require('node:assert/strict');
assert.equal(b,42);
assert.deepEqual([first.lineNumber,first.columnNumber],[2,73]);
assert.deepEqual([pos.lineNumber,pos.columnNumber],[5,11]);
console.log('ok');
"#, true);
}

// @ref LLP 0019.003#6-source-loader — live local variables, nested calls
// and closures must survive the caller's frame and moving collection.
#[test]
fn trusted_eval_keeps_lexical_bindings_out_of_global_scope() {
    check("scope.cjs", r#"
const assert = require("node:assert/strict");
const fixed = 40;
let extra = 2;
const __eval_scope = 1;
assert.equal(eval("let __eval_scope0=1; __eval_scope + __eval_scope0 + fixed"),42);
const before = globalThis.extra;
const marker = {};
function make(n) {
  function receiver() { "use strict"; return this; }
  assert.equal(eval("receiver()"), undefined);
  assert.equal(eval("arguments[0]"), n);
  assert.equal(eval("this"), marker);
  assert.equal(eval("var local = n + 1; local"), 4);
  assert.equal(eval("let n=100; eval('n + extra')"), 102);
  assert.deepEqual(eval("({n,extra})"), {n:3,extra:2});
  assert.equal(eval("typeof require"), "function");
  assert.throws(() => eval("fixed = 1"), TypeError);
  assert.throws(() => eval("later"), ReferenceError);
  assert.throws(() => eval("throw marker"), e => e === marker);
  const later = 4;
  return eval("(function (amount) { n += amount; return [n,extra,later]; })");
}
const inc = make.call(marker, 3);
extra++;
assert.deepEqual(inc(5), [8,3,4]);
assert.deepEqual(inc(2), [10,3,4]);
assert.equal(globalThis.extra,before);
assert.equal((0,eval)("typeof extra"),"undefined");
assert.equal(eval?.("typeof extra"),"undefined");
assert.equal((0,eval)("eval('6*7')"),42);
assert.equal(eval(marker),marker);
let i=0;
assert.equal(eval((i++, "fixed + 2"),i++),42);
assert.equal(i,2);
assert.equal(eval(eval("'fixed'")),40);
assert.throws(()=>eval("return 1"), SyntaxError);
console.log("ok");
"#, true);
    check("scope.mjs", r#"
import assert from 'node:assert/strict';
import path from 'node:path';
let value = 3;
assert.equal(eval("value += 6"), 9);
assert.equal(value, 9);
assert.equal(eval("this"), undefined);
assert.equal(eval("typeof require"), "undefined");
assert.equal(eval("path.dirname('/a/b')"), "/a");
assert.throws(()=>eval("path = 1"), TypeError);
assert.equal(eval("(function(){return this})()"), undefined);
console.log("ok");
"#, false);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — framework hooks
// may update the formatter under lockdown, without changing the descriptor.
#[test]
fn error_inspection_respects_shadowing_and_lockdown() {
    check("inspect.cjs", r#"
"use strict";
const assert = require('node:assert/strict');
const {inspect} = require('node:util');
const key = inspect.custom;
const descriptor = Object.getOwnPropertyDescriptor(Error.prototype, key);
Error.prototype[key] = function() { return "custom " + this.message; };
const err = new TypeError("hello");
assert.equal(inspect(err), "custom hello");
assert(!inspect(err,{customInspect:false}).includes("custom hello"));
err[key] = () => "own";
assert.equal(inspect(err),"own");
Object.defineProperty(err,key,{get(){throw Error("getter ran")}});
assert(!inspect(err).includes("custom hello"));
assert(Object.isFrozen(Error.prototype));
assert.deepEqual(Object.getOwnPropertyDescriptor(Error.prototype, key), descriptor);
assert.throws(()=>{Error.prototype[Symbol("unrelated")] = 1},TypeError);
console.log("ok");
"#, true);
}

#[test]
fn source_script_identity_and_completion() {
    check(
        "entry.mjs",
        r#"
import vm, {Script, runInThisContext, compileFunction} from 'node:vm';
import {isNativeError, isProxy} from 'node:util/types';
import {isBuiltin, builtinModules, createRequire} from 'node:module';
import assert from 'node:assert/strict';
const require = createRequire(import.meta.url);
assert.equal(vm,require('vm'));
assert.equal(vm,process.getBuiltinModule('vm'));
assert.ok(isBuiltin('vm') && isBuiltin('node:vm') && builtinModules.includes('vm'));
assert.equal((await import('node:vm')).Script,Script);
assert.equal(require('node:util').types.isNativeError,isNativeError);
assert.equal(require('node:util').types.isProxy, isProxy);
const pair = Proxy.revocable(function() {}, {get(){ throw Error("trap"); }});
assert.equal(isProxy(pair.proxy), true);
pair.revoke();
assert.equal(isProxy(pair.proxy), true);
assert.equal(isProxy(process.env), false);
assert.equal(isProxy(new Proxy(process.env, {})), true);
assert.equal(isProxy({get [Symbol.toStringTag]() {throw Error("tag")}}), false);
assert.equal(isProxy(null), false);
assert.equal(isNativeError(vm.runInNewContext('new SyntaxError("boom")')),true);
assert.equal(isNativeError(Object.create(Error.prototype)),false);
assert.equal(isNativeError({get [Symbol.toStringTag]() {throw new Error('unexpected')}}),false);
assert.equal(isNativeError(new Proxy(new Error(),{ get(){throw new Error('unexpected')} })),false);
assert.equal(isNativeError(Object.setPrototypeOf(new RangeError(),null)),true);
const privateLocal = 123;
assert.equal(runInThisContext('typeof privateLocal'),'undefined');
assert.equal(runInThisContext('this'),globalThis);
assert.equal(runInThisContext('"value";;'),'value');
assert.throws(()=>new Script('return 1'), SyntaxError);
const sentinel = globalThis.__sentinel = new Error('outer');
assert.throws(()=>runInThisContext('throw __sentinel'),e=>e===sentinel);
const script = new Script('globalThis.counter=(globalThis.counter||0)+1; counter;');
assert.equal(script.runInThisContext(),1);
assert.equal(script.runInThisContext(),2);
assert.equal(compileFunction('return a*b',['a','b'])(6,7),42);
assert.equal(runInThisContext('(function(exports) { exports.answer=42; return exports })')({}).answer,42);
console.log('ok');
"#,
        false,
    );
}

#[test]
fn isolated_globals_reusable_scripts_and_closures() {
    check(
        "entry.cjs",
        r#"
const vm=require('node:vm'), assert=require('assert/strict');
const a=vm.createContext({n:1}), b=vm.createContext({n:10});
assert.ok(vm.isContext(a));
assert.equal(vm.createContext(a),a);
assert.throws(()=>vm.runInContext('1',{}),{code:'ERR_INVALID_ARG_TYPE'});
const increment=new vm.Script('var saved = ++n; saved');
assert.equal(increment.runInContext(a),2);
assert.equal(increment.runInContext(b),11);
assert.equal(increment.runInContext(a),3);
assert.equal(a.saved,3);
assert.equal(b.saved,11);
assert.equal(vm.runInContext('saved',a),3);
vm.runInContext('globalThis.extra=7',a);
assert.equal(a.extra,7);
delete a.extra;
assert.equal(vm.runInContext('typeof extra',a),'undefined');
assert.equal(vm.runInContext('typeof process+","+typeof require',a),'undefined,undefined');
const add = vm.runInContext('(v=>x=>n+x+v)(1)',a);
a.n=40;
assert.equal(add(1),42);
assert.equal(vm.compileFunction('return n+x',['x'],{parsingContext:a})(2),42);
const disabled = vm.createContext({},{codeGeneration:{strings:false}});
assert.throws(()=>vm.runInContext('Function("return 1")()',disabled));
const meta = vm.runInNewContext('(function(){return {webpackChunkName:"answer",filter:/abc/i}})()');
assert.equal(meta.webpackChunkName,'answer');
assert.ok(meta.filter.test('ABC'));
console.log('ok');
"#,
        false,
    );
}

#[test]
fn context_global_and_descriptors_keep_their_owners() {
    check(
        "globals.cjs",
        r#"
const vm = require('node:vm'), assert = require('node:assert/strict');
let reads = 0, stored;
const key = Symbol('private');
const sandbox = { key, [key]: 11, get lazy(){ reads++; return 42 },
  get saved(){ return stored }, set saved(v){ stored = v } };
const ctx = vm.createContext(new Proxy(sandbox, {}));
const g = vm.runInContext('this',ctx);
assert.notEqual(g,ctx);
assert.equal(g.globalThis,g);
assert.notEqual(g.Object,Object);
assert.equal(g.Array,vm.runInContext('Array',ctx));
assert.equal(g.Symbol.for('same'),Symbol.for('same'));
assert.ok(Object.getOwnPropertyNames(g).includes('console'));
assert.equal(Object.hasOwn(ctx,'console'),false);
assert.equal(Object.getOwnPropertyDescriptor(g,'lazy').get,
             Object.getOwnPropertyDescriptor(sandbox,'lazy').get);
assert.equal(reads,0);
assert.equal(vm.runInContext('saved = lazy + this[key]; saved',ctx),53);
assert.equal(reads,1);
assert.equal(stored,53);
Object.defineProperty(g,'hidden',{value:31});
assert.equal(ctx.hidden,31);
assert.equal(Object.getOwnPropertyDescriptor(g,'hidden').writable,false);
const label = Symbol.for('label');
g[label] = g;
assert.equal(vm.runInContext('this[Symbol.for("label")] === this',ctx),true);
delete g[label];
assert.equal(Object.hasOwn(ctx,label),false);
// Test runners inject typed array constructors, then evaluate wrappers
// that return functions nested inside an object.
g.ArrayBuffer = ArrayBuffer;
g.Uint8Array = Uint8Array;
const obj = vm.runInContext('({ get answer(){return hidden+11}, fn(o){return o} })',ctx);
assert.equal(obj.answer,42);
assert.equal(obj.fn(obj),obj);
assert.equal(obj.fn(g),g);
assert.equal(obj.fn, obj.fn);
// Replacing a clock in a test environment subclasses the other VM's Date.
// A static assignment must leave the original constructor ready for reuse.
const Original = g.Date;
class Clock extends Original {}
Clock.isFake = true;
Clock.now = () => 42;
assert.ok(Object.hasOwn(Clock,'isFake'));
assert.equal(Clock.now(),42);
assert.equal(new Clock(17).getTime(),17);
assert.equal(Original.isFake,undefined);
assert.equal(vm.runInContext('Date.isFake',ctx),undefined);
// The derived new.target reaches the construct trap on explicit,
// forwarding and spread super calls. None of them should use [[Call]].
let seen;
const Wrapped = new Proxy(Date,{
  construct(target,args,ctor) { seen = ctor; return Reflect.construct(target,args,ctor); },
  apply() { assert.fail('unexpected call'); }
});
class Direct extends Wrapped { constructor(x) { super(x); } }
class Forward extends Wrapped {}
class Spread extends Wrapped { constructor(...args) { super(...args); } }
for (const Derived of [Direct,Forward,Spread]) {
  const date = new Derived(29);
  assert.equal(seen,Derived);
  assert.equal(date.getTime(),29);
  assert.ok(date instanceof Derived);
}
const Base = vm.runInContext(`class Parent {
  static get owner() { return this; }
  static set value(x) { this.written = x; }
}; Parent`,ctx);
class Child extends Base {}
Child.value = 7;
assert.equal(Child.owner,Child);
assert.equal(Child.written,7);
assert.equal(Base.owner,Base);
assert.equal(Base.written,undefined);
console.log('ok');
"#,
        true,
    );
}

#[test]
fn promises_cross_the_context_boundary_in_both_directions() {
    check(
        "jobs.cjs",
        r#"
const vm = require('vm'), assert = require('node:assert/strict');
const order = [], ctx = vm.createContext({order,setImmediate});
vm.runInContext('Promise.resolve().then(()=>order.push("inner"))',ctx);
order.push("outer");
Promise.resolve().then(()=>order.push("host"));
(async () => {
  assert.equal(await vm.runInContext('Promise.resolve(42)',ctx),42);
  assert.equal(order.join(','),'outer,inner,host');
  assert.equal(await vm.runInContext('new Promise(r=>setImmediate(()=>r(43)))',ctx),43);
  const next = vm.runInContext('(async x => (await x)+1)',ctx);
  assert.equal(await next(Promise.resolve(43)),44);
  await assert.rejects(next(Promise.reject(new Error('expected'))),/expected/);
  const isolated = vm.createContext({order},{microtaskMode:'afterEvaluate'});
  vm.runInContext('Promise.resolve().then(()=>order.push("immediate"))',isolated);
  assert.equal(order.at(-1),'immediate');
  console.log('ok');
})().catch(e=>{console.error(e.stack);process.exitCode=1});
"#,
        false,
    );
}

#[test]
fn script_timeout_preserves_the_caller_and_next_turn() {
    check(
        "entry.cjs",
        r#"
const vm=require('vm'), assert=require('node:assert/strict');
const env=vm.createContext({x:42});
const spin=new vm.Script('var end = Date.now() + 1500; while (Date.now() < end) {}');
const error={code:'ERR_SCRIPT_EXECUTION_TIMEOUT'};
assert.throws(()=>spin.runInThisContext({timeout:10}),error);
assert.equal(vm.runInThisContext('6*7'),42);
assert.throws(()=>spin.runInContext(env,{timeout:10}),error);
setImmediate(()=>{
  assert.equal(vm.runInContext('x',env),42);
  console.log('ok');
});
"#,
        false,
    );
}

#[test]
fn callbacks_round_trip_under_gc() {
    for stress in [false,true] {
        check(
            "entry.cjs",
            r#"
const vm=require('vm'), assert=require('assert/strict');
const obj={n:1,inc(v){this.n+=v;return this;}};
const env=vm.createContext({obj,twice:f=>f(f(0)),fail(){throw new TypeError('expected')}});
Object.defineProperty(env,'hidden',{value:5});
assert.equal(vm.runInContext('obj.inc(hidden)',env),obj);
assert.equal(obj.n,6);
assert.equal(vm.runInContext('twice(n=>n+21)',env),42);
assert.throws(()=>vm.runInContext('fail()',env),/expected/);
assert.equal(vm.runInContext('function get(){return obj.n};get',env),env.get);
obj.n=42;
assert.equal(env.get(),42);
assert.equal(vm.runInContext('Object.getOwnPropertyDescriptor(this,"hidden").enumerable',env),false);
console.log('ok');
"#,
            stress,
        );
    }
}

#[test]
fn repl_uses_persistent_lexicals_in_a_fresh_context() {
    check(
        "commands.mjs",
        r#"
import assert from "node:assert/strict";
import repl, {start, REPLServer, isValidSyntax} from "node:repl";
import {PassThrough} from "node:stream";
import {Interface} from "node:readline";
import {isContext} from "node:vm";
import {createRequire} from "node:module";
assert.equal(repl, createRequire(import.meta.url)("repl"));
assert.equal(repl, process.getBuiltinModule("node:repl"));
assert.equal(isValidSyntax("const x ="), false);
assert.equal(isValidSyntax("return 2"), false);
assert.equal(isValidSyntax("await 3"), true);
const input = new PassThrough(), output = new PassThrough();
let text = "";
output.on("data", d => text += d);
const r = start({input, output, terminal:false, prompt:"", ignoreUndefined:true});
assert.ok(r instanceof REPLServer && r instanceof Interface && isContext(r.context));
const before = r.context;
r.write("let x = 39\nconst add = () => ++x\nadd()\nx += 2\n({x})\n");
assert.equal(text, "40\n42\n{ x: 42 }\n");
assert.equal("x" in r.context, false);
r.write("add = 3\nlet x = 4\nadd()\n");
assert.match(text,/TypeError: Assignment to constant variable/);
assert.match(text,/SyntaxError: Identifier 'x' has already been declared/);
assert.equal(r.last,43);
r.write(".clear\n");
assert.notEqual(r.context,before);
text = "";
const exited = new Promise(resolve => r.once("exit",resolve));
r.write("typeof x\nconst value = await Promise.resolve(41)\n");
await new Promise(resolve => setImmediate(resolve));
r.write("value+1\n.exit\n");
await exited;
assert.equal(text,"'undefined'\n42\n");
console.log("ok");
"#,
        false,
    );
}

#[test]
fn repl_completion_avoids_calls_getters_and_proxy_traps() {
    check(
        "completion.cjs",
        r#"
const assert = require("node:assert/strict");
const {start,Recoverable} = require("node:repl");
const {PassThrough} = require("node:stream");
const streams = () => ({input:new PassThrough(), output:new PassThrough(), prompt:"", terminal:false});
const r = start(streams());
r.write("globalThis.hits = 0\n");
r.write("const obj = {key: {answer:42}, get hidden(){ hits++; return {} }}\n");
r.write("const proxy = new Proxy({}, {ownKeys(){hits++;return []}, getOwnPropertyDescriptor(){hits++}})\n");
let calls = 0;
for (const [prefix,matches] of [
  ["obj.key.a",["obj.key.answer"]],["obj.hidden.",[]],["proxy.",[]],
  ["proxy.side.",[]],["obj.hidden().",[]],["(hits++).",[]],
]) r.complete(prefix,(err,result) => {
  assert.ifError(err);
  assert.deepEqual(result[0],matches);
  calls++;
});
assert.equal(calls,6);
assert.equal(r.context.hits,0);
r.close();
const opts = streams();
let text = "";
opts.output.on("data",chunk => text += chunk);
const custom = start({...opts, eval(code,context,name,cb) {
  if (code === "more\n") return cb(new Recoverable(new SyntaxError()));
  cb(null,code.trim().toUpperCase());
}});
custom.write("more\nhere\n");
assert.equal(text,"| 'MORE\\nHERE'\n");
custom.close();
console.log("ok");
"#,
        true,
    );
}

#[test]
fn inspection_reuses_only_previously_formatted_diagnostics() {
    check(
        "err.cjs",
        r#"
const {inspect} = require("node:util");
const assert = require("node:assert/strict");
let calls = 0;
const err = Object.create(Error.prototype);
Object.defineProperties(err,{name:{value:"Failure"},message:{value:"invalid input"}});
Error.prepareStackTrace = () => { calls++; return "file.ts:1:7 diagnostic"; };
Error.captureStackTrace(err);
const print = v => inspect(v,{customInspect:false});
assert.match(print(err), /Failure: invalid input/);
assert.equal(calls,0);
assert.equal(err.stack,"file.ts:1:7 diagnostic");
assert.match(print(err), /file.ts:1:7 diagnostic/);
const trap = () => { throw Error("inspection ran user code"); };
Object.defineProperty(err,"stack",{get:trap});
assert.match(print(err), /Failure: invalid input/);
print(Object.create(Error.prototype, {message:{get:trap}}));
print(new Proxy(err, {get:trap, getPrototypeOf:trap, getOwnPropertyDescriptor:trap}));
assert.equal(calls,1);
console.log("ok");
"#,
        false,
    );
}

// @ref LLP 0019.003#63-script-contexts — loader choice follows a script
// into delayed calls. Indirect eval uses the context's own choice.
#[test]
fn vm_imports_bind_to_the_script_and_resolve_in_the_main_loader() {
    check("dynamic.mjs", r#"
import assert from 'node:assert/strict';
import vm from 'node:vm';
import fs from 'node:fs';
import {pathToFileURL} from 'node:url';
import path from 'node:path';
const warnings = [];
process.emitWarning = (message,type) => warnings.push([message,type]);
const dynamic = vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER;
assert.equal(typeof dynamic, 'symbol');
const dir = fs.mkdtempSync(path.resolve("vm-"));
const file = path.join(dir, "plugin.mjs");
const filename = path.join(dir, "entry.cjs");
const opts = {filename, importModuleDynamically:dynamic};
const box = vm.createContext({}, {importModuleDynamically:dynamic});
try {
  const request = new vm.Script('specifier => import(specifier)', opts);
  const denied = new vm.Script('specifier => import(specifier)').runInContext(box);
  const load = request.runInContext(box);
  const main = request.runInThisContext();
  const fn = vm.compileFunction('return async () => (await import(name)).answer', ['name'],
    {...opts,parsingContext:box});
  const later = fn('./plugin.mjs');
  await assert.rejects(load('./plugin.mjs'),{code:'ERR_MODULE_NOT_FOUND'});
  fs.writeFileSync(file,'export const answer = 42; export const obj = {};');
  const first = await main('./plugin.mjs');
  assert.equal(await later(),42);
  assert.equal(await load('./plugin.mjs'),first);
  assert.equal(await load('node:fs'),await import('node:fs'));
  assert.equal(await vm.runInContext('Promise.resolve("import(\'node:fs\')").then(eval)',box),await import('node:fs'));
  await assert.rejects(denied('node:fs'),{code:'ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING'});
  await assert.rejects(vm.compileFunction('return import("node:fs")')(),
    {name:'TypeError',code:'ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING'});
  await assert.rejects(vm.runInThisContext('import("node:fs")',{importModuleDynamically(){throw Error("called")}}),
    {name:'TypeError',code:'ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG'});
  assert.throws(()=>new vm.Script('0',{importModuleDynamically:null}),{code:'ERR_INVALID_ARG_TYPE'});
  assert.equal(vm.runInContext('typeof require + ":" + typeof __ibex_link_source',box),'undefined:undefined');
  assert.deepEqual(Object.keys(box),[]);
  fs.unlinkSync(file);
  const other = new vm.Script('import("./plugin.mjs")',{...opts,filename:pathToFileURL(filename).href+"?new"});
  await assert.rejects(other.runInThisContext(),{code:'ERR_MODULE_NOT_FOUND'});
  assert.equal(await main('./plugin.mjs'),first);
  assert.equal(await load('./plugin.mjs'),first);
  assert.equal(warnings.length,1);
  assert.equal(warnings[0][1],"ExperimentalWarning");
  assert.match(warnings[0][0],/USE_MAIN_CONTEXT_DEFAULT_LOADER/);
  console.log('ok');
} finally {
  fs.rmSync(dir,{recursive:true,force:true});
}
"#, true);
}

// @ref LLP 0019.003#6-source-loader — reusing a static request after
// unlink must not resolve a different request to the same missing file.
#[test]
fn static_imports_seed_only_their_own_dynamic_resolution() {
    let dir = TempDir::new("static_imports");
    std::fs::write(dir.path().join("static-dep.mjs"), "export default 42").unwrap();
    std::fs::write(dir.path().join("data.json"), r#"{"ok":true}"#).unwrap();
    std::fs::write(dir.path().join("main.mjs"), r#"
import * as plugin from './static-dep.mjs';
import data from './data.json' with {type:'json'};
import fs from 'node:fs';
import assert from 'node:assert/strict';
fs.unlinkSync(new URL('./static-dep.mjs',import.meta.url));
fs.unlinkSync(new URL('./data.json',import.meta.url));
const json = './data.json';
assert.equal((await import(json,{with:{type:'json'}})).default,data);
await assert.rejects(import(json),{code:'ERR_MODULE_NOT_FOUND'});
const name = process.argv[2];
assert.equal(await import(name), plugin);
await assert.rejects(import('././static-dep.mjs'),{code:'ERR_MODULE_NOT_FOUND'});
console.log('ok');
"#).unwrap();
    assert_eq!(super::run_node_fixture(&dir, "main.mjs", &["./static-dep.mjs"]), "ok\n");
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — source constructor metadata.
#[test]
fn native_error_identity_and_source_constructor_extensions() {
    check("identity.cjs", r#"
"use strict";
const assert = require('node:assert/strict');
const key = Symbol.for("example.errors");
const registry = Object.freeze({id:1});
Object.defineProperty(Error,key,{value:registry});
assert.equal(require("node:vm").runInThisContext('Error[Symbol.for("example.errors")]'), registry);
const cause = new Error("origin");
for (const C of [Error,TypeError,RangeError,SyntaxError,URIError,ReferenceError,EvalError,AggregateError]) {
  const args = C === AggregateError ? [[cause],"job",{cause}] : ["job",{cause}];
  assert.equal(C[key],registry);
  assert.equal(C.prototype.constructor,C);
  if (C !== Error) assert.equal(Object.getPrototypeOf(C),Error);
  class AppError extends C {}
  for (const e of [new C(...args), C(...args), new AppError(...args)]) {
    assert(Error.isError(e));
    assert(e instanceof Error && e instanceof C);
    assert.equal(e.cause,cause);
    assert.equal(e.message,"job");
    assert.equal(e.constructor,e instanceof AppError ? AppError : C);
    if (C === AggregateError) assert.equal(e.errors[0],cause);
    assert.equal(typeof e.stack,"string");
  }
  const derived = Object.create(C.prototype);
  derived.constructor = AppError;
  assert.equal(derived.constructor,AppError);
}
let thrown;
try { null.invalid(); } catch (err) { thrown = err; }
assert(thrown instanceof TypeError && thrown instanceof Error);
assert.equal(thrown.constructor,TypeError);
assert.equal(thrown.constructor[key],registry);
assert.equal((new Error()).constructor[key],registry);
assert.equal(Object.getOwnPropertyDescriptor(Error,key).enumerable,false);
// Source constructor metadata leaves prototypes and global bindings locked.
for (const C of [Error,TypeError,RangeError,SyntaxError,URIError,ReferenceError,EvalError,AggregateError]) {
  assert(Object.isFrozen(C.prototype));
  const desc = Object.getOwnPropertyDescriptor(globalThis,C.name);
  assert(!desc.configurable && !desc.writable && desc.value === C);
  assert.throws(() => { C.prototype.constructor = class {}; }, TypeError);
}
assert(Object.isFrozen(Function.prototype));
assert(Object.isFrozen(Object));
console.log("ok");
"#, true);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — stack limits and formatting.
#[test]
fn error_stack_hooks_are_replaceable_data_properties_in_source() {
    check("format.cjs", r#"
"use strict";
const assert = require('node:assert/strict');
const old = Object.getOwnPropertyDescriptor(Error,"prepareStackTrace");
const limit = Object.getOwnPropertyDescriptor(Error,"stackTraceLimit");
assert.deepEqual(limit,{value:10,writable:true,enumerable:true,configurable:true});
class ValidationError extends Error {}
ValidationError.stackTraceLimit = 6;
assert.equal(Error.stackTraceLimit,10);
let reads = 0;
Object.defineProperty(Error,"stackTraceLimit",{get(){ reads++; return 1; },configurable:true});
assert.equal(typeof Error("hidden").stack, "undefined");
assert.equal(reads,0);
Object.defineProperty(Error,"stackTraceLimit",{...limit,value:1});
function task() { return new ValidationError("broken"); }
const failure = task();
Object.defineProperty(Error,"prepareStackTrace",{configurable:true,value:function(error,frames) {
  assert.equal(this,Error);
  assert.equal(error,failure);
  return [frames.length,frames[0].getFunctionName()];
}});
const stack = failure.stack;
assert.deepEqual(stack,[1,"task"]);
Object.defineProperty(Error,"prepareStackTrace",old);
assert.equal(failure.stack,stack);
assert.equal(typeof new Error("ok").stack,"string");
delete Error.stackTraceLimit;
assert.equal(new Error().stack,undefined);
Object.defineProperty(Error,"stackTraceLimit",limit);
console.log("ok");
"#, true);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — subclasses and aggregate errors.
#[test]
fn super_frames_are_hidden_only_for_the_error_under_construction() {
    check("chain.cjs", r#"
"use strict";
const assert = require('node:assert/strict');
let formatted = 0;
Error.prepareStackTrace = (error,frames) => {
  formatted++;
  assert.equal(error.constructor.prototype,Object.getPrototypeOf(error));
  return frames.slice(0,2).map(frame=>frame.getFunctionName());
};
class Base extends Error {
  constructor() {
    super("base");
    this.nested = new Error("nested");
    this.target = {};
    Error.captureStackTrace(this.target);
  }
}
class Forward extends Base {}
class Many extends AggregateError {}
function build() {
  return [new Forward(),new Many([1,2],"bad")];
}
const [failure,many] = build();
assert.equal(formatted,0);
assert.equal(failure.stack[0],"build");
assert.deepEqual(failure.nested.stack,["Base","Forward"]);
assert.deepEqual(failure.target.stack,["Base","Forward"]);
assert.equal(many.stack[0],"build");
assert.deepEqual(many.errors,[1,2]);
assert.equal(formatted,4);
Promise.any([Promise.reject("first"), Promise.reject("second")]).catch(err => {
  assert.equal(err.constructor,AggregateError);
  assert.deepEqual(err.errors,["first","second"]);
  assert(Array.isArray(err.stack));
  assert.equal(formatted,5);
  console.log("ok");
});
"#, true);
}

#[cfg(feature = "workers")]
// @ref LLP 0019.003#3-built-in-identity-and-discovery — per-worker ownership.
#[test]
fn source_workers_isolate_error_registries() {
    check("worker.cjs", r#"
"use strict";
const {Worker,isMainThread,parentPort} = require("node:worker_threads");
const assert = require("node:assert/strict");
const key = Symbol.for("app.error.types");
assert(!Object.hasOwn(Error,key));
Object.defineProperty(Error,key,{value:isMainThread ? "main" : "worker"});
if (isMainThread) {
  const worker = new Worker(__filename);
  worker.once("message",msg => {
    assert.equal(msg,"worker");
    assert.equal(TypeError[key],"main");
    console.log("ok");
  });
} else {
  parentPort.postMessage(new TypeError().constructor[key]);
}
"#, true);
}

// @ref LLP 0019.003#35-large-argument-lists — cross-module calls like
// Webpack's generated hooks consume native frames on the spread fallback.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn generated_hooks_can_spread_across_modules_and_recover_from_overflow() {
    check("hooks.cjs", r#"
const assert = require("node:assert/strict");
const hook = new Function("call,n", "return n ? call(...[n-1]) : 42");
function run(n) { return hook(...[run,n]); }
const factory = new Function("call,n", "if (n) return call(n-1); this.value = 42");
function create(n) { return new factory(...[create,n]); }
assert.equal(run(40), 42);
assert.equal(create(40).value, 42);
assert.throws(() => run(-1), RangeError);
assert.throws(() => create(-1), RangeError);
assert.equal(run(40), 42);
console.log("ok");
"#, false);
}

// @ref LLP 0019.003#63-script-contexts — re-enter the same context,
// capture from either side, then read the stack after returning.
#[test]
fn stack_traces_cross_script_callbacks() {
    check("stack.cjs", include_str!("../fixtures/context-stack.cjs"), true);
}
