//! @ref LLP 0019.003#47-node-and-web-streams — compare the public APIs
//! with Node using real streams, including cancellation and re-opening.
use super::streams::check;

#[test]
fn split_input_pending_reads_and_errors() {
    check(
        r#"
import assert from "node:assert/strict";
import {PassThrough} from "node:stream";
import {createInterface} from "node:readline";
const input = new PassThrough();
const rl = createInterface({input, crlfDelay:Infinity});
const it = rl[Symbol.asyncIterator]();
assert.equal(it,rl[Symbol.asyncIterator]());
const a = it.next(), b = it.next();
const text = Buffer.from("a🙂\r");
input.write(text.subarray(0,3));
input.write(text.subarray(3));
input.end("\nb\u2028c\u2029last");
assert.deepEqual(await a,{value:"a🙂",done:false});
assert.deepEqual(await b,{value:"b",done:false});
const rest = [];
for await (const line of rl) rest.push(line);
assert.deepEqual(rest,["c","last"]);
assert.equal(input.listenerCount("data"),0);
const stream = new PassThrough();
const reader = createInterface(stream);
const lines = reader[Symbol.asyncIterator]();
const err = new Error("input failed");
const result = lines.next().catch(e => e);
const last = lines.next();
stream.emit("error",err);
assert.equal(await result,err);
assert.equal((await last).done,true);
assert.equal(reader.listenerCount("line"),0);
reader.close();
console.log("ok");
"#,
        &[],
        true,
    );
}

#[test]
fn queued_lines_pause_and_resume_the_producer() {
    check(
        r#"
import assert from "node:assert/strict";
import {PassThrough} from "node:stream";
import {createInterface} from "node:readline";
const input = new PassThrough();
const rl = createInterface(input);
const it = rl[Symbol.asyncIterator]();
const mark = it[Symbol.for("nodejs.watermarkData")];
assert.equal(mark.high,1024);
input.write("a\n".repeat(1024));
assert.equal(input.isPaused(),false);
input.write("b\n");
assert.equal(input.isPaused(),true);
assert.equal(mark.size,1025);
for (let i=0; i<1024; i++) assert.equal((await it.next()).value,"a");
assert.equal(input.isPaused(),true);
assert.equal((await it.next()).value,"b");
assert.equal(input.isPaused(),false);
input.end();
assert.equal((await it.next()).done,true);
console.log("ok");
"#,
        &[],
        false,
    );
}

#[test]
fn questions_cancellation_and_callback_interface() {
    check(
        r#"
import assert from "node:assert/strict";
import {PassThrough} from "node:stream";
import {getEventListeners} from "node:events";
import {inherits, promisify} from "node:util";
import {Interface, promises} from "node:readline";
import rp, {createInterface} from "node:readline/promises";
assert.equal(promises,rp);
const input = new PassThrough(), output = new PassThrough();
const r = createInterface({input,output,prompt:"orig"});
const ac = new AbortController();
const aborted = r.question("cancel",{ signal:ac.signal }).catch(err => err);
ac.abort("reason");
const error = await aborted;
assert.equal(error.code,"ABORT_ERR");
assert.equal(error.cause,"reason");
assert.equal(r.getPrompt(),"orig");
const next = new AbortController();
const answer = r.question("again",{signal:next.signal});
input.write("ok\n");
assert.equal(await answer,"ok");
assert.equal(getEventListeners(next.signal,"abort").length,0);
r.close();
assert.equal((await r.question("closed").catch(e => e)).code,"ERR_USE_AFTER_CLOSE");
function Legacy() { Interface.call(this,input,output); }
inherits(Legacy,Interface);
const cli = new Legacy();
const question = promisify(cli.question).bind(cli);
const value = question("name");
cli.write("ibex\n");
assert.equal(await value,"ibex");
cli.close();
const other = Interface(input);
assert.ok(other instanceof Interface);
other.close();
console.log("ok");
"#,
        &[],
        true,
    );
}

#[test]
fn editing_history_and_terminal_cleanup() {
    check(
        r#"
import assert from "node:assert/strict";
import {PassThrough} from "node:stream";
import {createInterface} from "node:readline";
const input = new PassThrough(), output = new PassThrough();
const modes = [], lines = [];
input.setRawMode = mode => modes.push(mode);
const c = new AbortController();
const r = createInterface({input,output,terminal:true,signal:c.signal,historySize:2});
r.on("line", line => lines.push(line));
input.write("Ix\x1b[");
input.write("Dbe\r");
input.write("\x1b[A!\r");
assert.deepEqual(lines,["Ibex","Ibex!"]);
assert.deepEqual(r.history,["Ibex!","Ibex"]);
c.abort();
assert.deepEqual(modes,[true,false]);
assert.equal(input.listenerCount("keypress"),0);
assert.equal(output.listenerCount("resize"),0);
const again = createInterface({input,output,terminal:true});
again.on("line", line => lines.push(line));
const bytes = Buffer.from("π\r");
input.write(bytes.subarray(0,1));
input.write(bytes.subarray(1));
again.close();
assert.deepEqual(lines,["Ibex","Ibex!","π"]);
assert.deepEqual(modes,[true,false,true,false]);
console.log("ok");
"#,
        &[],
        true,
    );
}

#[test]
fn batched_cursor_writes() {
    check(
        r#"
import assert from "node:assert/strict";
import {PassThrough} from "node:stream";
import {Readline} from "node:readline/promises";
const output = new PassThrough();
let text = "";
output.on("data",chunk => text+=chunk);
const r = new Readline(output);
r.moveCursor(5,0).rollback().clearLine(-1).moveCursor(2,-1).cursorTo(1,2).clearScreenDown();
assert.equal(text,"");
await r.commit();
assert.equal(text,"\x1b[1K\x1b[2C\x1b[1A\x1b[3;2H\x1b[0J");
console.log("ok");
"#,
        &[],
        true,
    );
}

#[test]
fn event_iterator_close_and_water_marks() {
    check(
        r#"
import assert from "node:assert/strict";
import {on, EventEmitter} from "node:events";
const source = new EventEmitter();
const calls = [];
source.pause = () => calls.push("pause");
source.resume = () => calls.push("resume");
const it = on(source,"data",{highWaterMark:1,lowWaterMark:1,close:["end"]});
const mark = it[Symbol.for("nodejs.watermarkData")];
source.emit("data","a",1);
source.emit("data","b",2);
assert.equal(mark.isPaused,true);
assert.deepEqual((await it.next()).value,["a",1]);
assert.equal(mark.size,1);
assert.deepEqual((await it.next()).value,["b",2]);
assert.deepEqual(calls,["pause","resume"]);
const last = it.next();
source.emit("end");
assert.equal((await last).done,true);
assert.deepEqual(source.eventNames(),[]);
console.log("ok");
"#,
        &[],
        true,
    );
}

// @ref LLP 0019.003#47-node-and-web-streams — repeated terminal prompts may share one destination.
#[test]
fn legacy_pipe_keeps_stdio_writable_across_prompts() {
    check(
        r#"
import assert from "node:assert/strict";
import {Stream} from "node:stream";
for (const dest of [process.stdout,process.stderr]) {
  for (let i=0; i<2; i++) {
    const source = new Stream();
    source.pipe(dest);
    source.emit("end");
    source.emit("close");
    assert.ok(dest.writable);
    assert.equal(dest.writableEnded,false);
    assert.equal(dest.destroyed,false);
  }
}
console.log("ok");
"#,
        &[],
        true,
    );
}

// @ref LLP 0019.003#4-scheduling — warning counts cross the callback and
// promise APIs. A refresh within the callback keeps one async resource.
#[test]
fn timer_delays_and_callback_context() {
    check(
        r#"
import assert from "node:assert/strict";
import {setTimeout as sleep, setInterval as every} from "node:timers/promises";
import {AsyncLocalStorage, createHook, executionAsyncResource} from "node:async_hooks";
import {getEventListeners} from "node:events";

const guard = setTimeout(() => process.exit(2), 8000);
const warnings = [];
process.on("warning", w => warnings.push([w.name, w.message.split("\n")[0]]));
for (const f of [setTimeout,setInterval,setImmediate])
  assert.throws(() => f(null), {code:"ERR_INVALID_ARG_TYPE"});
assert.throws(() => setTimeout(() => {}, 1n), TypeError);
let reads = 0;
const fraction = setTimeout(() => assert.fail(), {valueOf() { reads++; return "12.5"; }});
assert.equal(fraction._idleTimeout, 12.5);
assert.equal(reads, 1);
clearInterval(String(+fraction));
assert.equal(fraction._onTimeout, undefined);
assert.equal(fraction._idleTimeout, -1);
const max = setTimeout(() => assert.fail(), 2147483647);
assert.equal(max._idleTimeout, 2147483647);
clearTimeout(max);
for (const ms of [0, undefined, NaN, -2, -3]) clearTimeout(setTimeout(() => {}, ms));
assert.deepEqual(warnings, []);
await sleep(NaN);
await sleep(2 ** 31);
for await (const result of every(Infinity, "value")) { assert.equal(result, "value"); break; }
assert.deepEqual(warnings, [
  ["TimeoutNaNWarning","NaN is not a number."],
  ["TimeoutNegativeWarning","-2 is a negative number."],
  ["TimeoutOverflowWarning","2147483648 does not fit into a 32-bit signed integer."],
  ["TimeoutOverflowWarning","Infinity does not fit into a 32-bit signed integer."],
]);

const store = new AsyncLocalStorage();
const resources = new Map(), gone = [];
const hook = createHook({
  init(id,type,trigger,resource) { if (type === "Timeout") resources.set(id,resource); },
  destroy(id) { if (resources.has(id)) gone.push(resources.get(id)); }
}).enable();
let timer, calls = 0;
await new Promise(resolve => {
  timer = store.run("owner", () => setTimeout(function(value) {
    assert.equal(store.getStore(), "owner");
    assert.equal(executionAsyncResource(), this);
    assert.equal(this, timer);
    assert.equal(value, 42);
    if (++calls === 1) this.refresh();
    else resolve();
  }, 1, 42));
});
await new Promise(resolve => setImmediate(resolve));
hook.disable();
assert.equal(calls, 2);
assert.equal(resources.size, 1);
assert.equal(gone.length, 1);
assert.equal(gone[0], timer);
await assert.rejects(sleep(1, null, false), /ERR_INVALID_ARG_TYPE/);
await assert.rejects(every(1, null, {signal:{}}).next(), /ERR_INVALID_ARG_TYPE/);
await assert.rejects(sleep(1, null, {signal:AbortSignal.abort(), ref:0}), /ERR_INVALID_ARG_TYPE/);
const signal = Object.assign(new EventTarget(), {aborted:false});
const it = every(1, "ok", {signal});
assert.equal((await it.next()).value, "ok");
assert.equal(getEventListeners(signal,"abort").length, 1);
await it.return();
assert.equal(getEventListeners(signal,"abort").length, 0);
clearTimeout(guard);
console.log("ok");
"#,
        &["--no-warnings"],
        true,
    );
}

// @ref LLP 0019.003#4-scheduling — npm refreshes an unreferenced interval while rendering.
#[test]
fn refresh_reschedules_without_reviving_cancelled_timers() {
    check(
        r#"
import assert from "node:assert/strict";
import {AsyncLocalStorage} from "node:async_hooks";
const store = new AsyncLocalStorage();
const calls = [];
await new Promise((resolve,reject) => {
  const interval = setInterval(() => reject(new Error("cleared interval fired")),1);
  const id = +interval;
  assert.equal(interval.unref().refresh(),interval);
  assert.equal(interval.hasRef(),false);
  assert.equal(+interval,id);
  clearTimeout(id);
  interval.refresh();
  const t = store.run("cli",() => setTimeout(function(value) {
    assert.equal(this,t);
    calls.push([store.getStore(),value]);
    if (calls.length===2) {
      assert.equal(t.refresh(),t);
    } else {
      clearTimeout(t);
      resolve();
    }
  },1,"tick"));
  setTimeout(() => calls.push("first"),1);
  t.refresh();
  clearImmediate(t);
});
assert.deepEqual(calls,["first",["cli","tick"],["cli","tick"]]);
setImmediate(() => { throw new Error("unreferenced immediate"); }).unref();
console.log("ok");
"#,
        &[],
        true,
    );
}

// @ref LLP 0019.003#6-source-loader — promzard seeds its template module with these paths.
#[test]
fn template_module_search_paths() {
    check(
        r#"
import assert from "node:assert/strict";
import Module, {_nodeModulePaths} from "node:module";
import {resolve} from "node:path";
assert.equal(_nodeModulePaths,Module._nodeModulePaths);
assert.throws(() => _nodeModulePaths(null),{code:"ERR_INVALID_ARG_TYPE"});
const dir = resolve("templates/node_modules/tool");
const mod = new Module(resolve(dir,"init.js"));
mod.paths = Module._nodeModulePaths(dir);
assert.deepEqual(mod.paths.slice(0,2),[resolve(dir,"node_modules"),resolve("templates/node_modules")]);
assert.equal(mod.paths.at(-1),resolve("/node_modules"));
console.log("ok");
"#,
        &[],
        true,
    );
}
