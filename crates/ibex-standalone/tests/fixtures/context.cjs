"use strict";
// @ref LLP 0019.003#43-async-context — run unchanged with Node or either Ibex host.
const assert = require("node:assert/strict");
const { AsyncLocalStorage, AsyncResource, createHook, executionAsyncId,
        executionAsyncResource } = require("node:async_hooks");
const dc = require("diagnostics_channel");
const fs = require("fs");
const storage = new AsyncLocalStorage({ name:"task", defaultValue:"outside" });
const get = () => storage.getStore();
let release;
const gate = new Promise(resolve => { release = resolve; });

function task(name) {
  return storage.run(name, async () => {
    const pending = gate.then(get);
    const snapshot = AsyncLocalStorage.snapshot();
    const bound = AsyncLocalStorage.bind(get);
    const resource = new AsyncResource("task");
    await 1;
    assert.equal(get(), name);
    await Promise.resolve();
    assert.equal(get(), name);
    assert.equal(await pending, name);
    for (const schedule of [process.nextTick, queueMicrotask, setImmediate, setTimeout]) {
      assert.equal(await new Promise(resolve => schedule(() => resolve(get()))), name);
    }
    const file = await new Promise((resolve, reject) => {
      fs.readFile("context.cjs", (err, bytes) => {
        if (err) return reject(err);
        assert.equal(get(), name);
        resolve(bytes);
      });
    });
    const copied = {};
    for (const key in Buffer) if (Buffer.hasOwnProperty(key)) copied[key] = Buffer[key];
    assert(copied.isBuffer(file));
    assert.equal(await Promise.reject("expected").catch(get), name);
    assert.equal(await Promise.resolve({ then(resolve) { resolve(get()); } }), name);
    storage.run("other", () => {
      assert.equal(snapshot(get), name);
      assert.equal(bound(), name);
      assert.equal(resource.runInAsyncScope(get), name);
      assert.equal(get(), "other");
    });
    return get();
  });
}

async function disposal() {
  const events = [];
  const group = dc.boundedChannel("scope");
  group.start.bindStore(storage, item => item.name);
  group.subscribe({start() { events.push("start-" + get()); }, end() { events.push("end-" + get()); }});
  const resource = name => ({name, [Symbol.dispose]() { events.push(this.name); }});
  async function work() {
    using scope = group.withScope({name:"request"});
    using one = resource("one"), two = resource("two");
    one[Symbol.dispose] = () => assert.fail("looked up twice");
    await using last = {
      async [Symbol.asyncDispose]() {
        await Promise.resolve();
        events.push("async-" + get());
      }
    };
    await 0;
    return get();
  }
  assert.equal(await storage.run("outer", work), "request");
  assert.equal(get(), "outside");
  assert.equal(events.join(), "start-request,async-request,two,one,end-request");
  const manual = storage.withScope("manual");
  manual.dispose();
  manual[Symbol.dispose]();
  assert.equal(get(), "outside");

  events.length = 0;
  function* items() {
    try { yield resource("a"); yield resource("b"); }
    finally { events.push("closed"); }
  }
  for (using item of items()) {
    if (item.name === "a") continue;
    break;
  }
  assert.throws(() => { using a = resource("good"), b = {}; }, TypeError);
  assert.equal(events.join(), "a,b,closed,good");
  try {
    using sync = { [Symbol.dispose]() { throw "sync"; } };
    await using asyncItem = { async [Symbol.asyncDispose]() { await 0; throw "async"; } };
    throw undefined;
  } catch (err) {
    assert(err instanceof SuppressedError);
    assert.equal(err.error, "sync");
    assert.equal(err.suppressed.error, "async");
    assert.equal(err.suppressed.suppressed, undefined);
  }

  events.length = 0;
  {
    using timeout = setTimeout(() => assert.fail("cancelled"), 10000);
    using sync = resource("sync");
    await using a = null, b = undefined;
    queueMicrotask(() => { events.push(1); queueMicrotask(() => events.push(2)); });
  }
  events.push("after");
  await 0;
  assert.equal(events.join(), "1,sync,after,2");
}

async function main() {
  await disposal();
  const jobs = [task("A"), task("B")];
  storage.run("release", release);
  assert.equal((await Promise.all(jobs)).join(","), "A,B");
  assert.equal(get(), "outside");
  const seen = [];
  const channel = dc.channel("work");
  const first = () => { seen.push("first"); channel.unsubscribe(first); };
  channel.subscribe(first);
  channel.subscribe(() => seen.push(get()));
  channel.bindStore(storage, item => item.name);
  assert.equal(channel.runStores({name:"one"}, get), "one");
  channel.runStores({name:"two"}, get);
  assert.equal(seen.join(","), "first,one,two");
  assert.equal(get(), "outside");

  const trace = dc.tracingChannel("test");
  const phases = [];
  const handlers = {};
  for (const key of ["start", "end", "asyncStart", "asyncEnd", "error"]) {
    handlers[key] = () => phases.push(key);
  }
  trace.subscribe(handlers);
  assert.equal(trace.traceSync(() => 1), 1);
  assert.equal(await trace.tracePromise(async () => 2), 2);
  assert.equal(await new Promise(resolve => {
    trace.traceCallback(cb => process.nextTick(cb, null, 3), -1, {}, null,
      (err, value) => resolve(value));
  }), 3);
  assert.throws(() => trace.traceSync(() => { throw Error("caught"); }));
  assert.equal(phases.join(","), "start,end,start,end,asyncStart,asyncEnd,start,end,asyncStart,asyncEnd,start,error,end");
  trace.unsubscribe(handlers);

  const calls = [];
  let id;
  const hook = createHook({
    init(n, type) { if (type === "manual") { id = n; calls.push("init"); } },
    before(n) { if (n === id) calls.push("before"); },
    after(n) { if (n === id) calls.push("after"); },
    destroy(n) { if (n === id) calls.push("destroy"); },
  }).enable();
  const manual = new AsyncResource("manual");
  manual.runInAsyncScope(() => {
    assert.equal(executionAsyncId(), id);
    assert.equal(executionAsyncResource(), manual);
  });
  manual.emitDestroy();
  await new Promise(resolve => setImmediate(resolve));
  hook.disable();
  assert.equal(calls.join(","), "init,before,after,destroy");
  console.log("ok");
}
main().catch(e => { console.error(e.stack); process.exitCode = 1; });
