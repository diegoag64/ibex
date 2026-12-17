import assert from 'node:assert/strict';
import {setImmediate as turn} from 'node:timers/promises';
import {transferableAbortController} from 'node:util';
import {getEventListeners} from 'node:events';
const parent = new AbortController();
let seen = [];
function handler({target}) { seen.push(target.reason); }
function observe(source) {
  const intermediate = AbortSignal.any([source.signal]);
  const sig = AbortSignal.any([intermediate]);
  sig.addEventListener("abort",handler);
  return [new WeakRef(intermediate),new WeakRef(sig)];
}
const [middle,live] = observe(parent);
const [,orphan] = observe(new AbortController());
const [,removed] = observe(parent);
removed.deref().removeEventListener("abort",handler);
const timer = new WeakRef(AbortSignal.timeout(600000));
function pending() {
  const t = AbortSignal.timeout(600000);
  const combined = AbortSignal.any([t,parent.signal]);
  combined.onabort = handler;
  return new WeakRef(t);
}
const timed = pending();
const ac = transferableAbortController();
function forgotten() {
  const signal = structuredClone(ac.signal,{transfer:[ac.signal]});
  return new WeakRef(signal);
}
const forgottenSignal = forgotten();
const waiting = new WeakRef(structuredClone(ac.signal,{transfer:[ac.signal]}));
waiting.deref().onabort = handler;
await turn();
gc();
for(const [name,ref] of Object.entries({middle,orphan,removed,timer,forgottenSignal})) assert.equal(ref.deref(),undefined,name);
for(const [name,ref] of Object.entries({live,timed,waiting})) assert.ok(ref.deref(),name);
parent.abort('now');
assert.deepEqual(seen,['now','now']);
await turn();await turn();await turn();
assert.equal(getEventListeners(ac.signal,'abort').length,1);
gc();
assert.equal(live.deref(),undefined);
assert.equal(timed.deref(),undefined);
ac.abort('remote');
await turn();await turn();await turn();
assert.deepEqual(seen,['now','now','remote']);
console.log('ok');
