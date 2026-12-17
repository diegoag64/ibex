import assert from 'node:assert/strict';
import {inspect, transferableAbortSignal, transferableAbortController} from 'node:util';
import {once} from 'node:events';

const controller = transferableAbortController();
const {signal} = controller;
assert.equal(transferableAbortSignal(signal),signal);
assert.throws(() => transferableAbortSignal({aborted:true}),{code:'ERR_INVALID_ARG_TYPE'});
assert.equal(inspect(controller,{depth:1}), 'AbortController { signal: [AbortSignal] }');
assert.equal(inspect(controller,{depth:null}), 'AbortController { signal: AbortSignal { aborted: false } }');
assert.throws(() => new AbortSignal(),{code:'ERR_ILLEGAL_CONSTRUCTOR'});
assert.throws(() => AbortSignal.any({length:0}),{code:'ERR_INVALID_ARG_TYPE'});
assert.throws(() => AbortSignal.any([AbortSignal.abort(),null]),{
  code:'ERR_INVALID_ARG_TYPE',message:'signals[1] is not of type AbortSignal.',
});
const descriptor = Object.getOwnPropertyDescriptor(Event.prototype,'isTrusted');
assert.equal(descriptor.configurable,false);
assert.equal(Object.hasOwn(new Event('abort'),'isTrusted'),false);

const normal = new AbortController().signal;
assert.deepEqual(structuredClone(normal),{});
assert.throws(() => structuredClone(normal,{transfer:[normal]}),{name:'DataCloneError'});
assert.throws(() => structuredClone(signal),{name:'DataCloneError'});
const buffer = new ArrayBuffer(4);
assert.throws(() => structuredClone([signal,() => {}],{transfer:[buffer,signal]}),{name:'DataCloneError'});
assert.equal(buffer.byteLength,4);

const deadline = setTimeout(() => { throw Error('cancel did not arrive'); },5000);
const local = structuredClone(signal,{transfer:[signal]});
const {port1,port2} = new MessageChannel();
const message = once(port2,'message');
port1.postMessage([signal,signal],[signal]);
const [[remote,alias]] = await message;
assert.equal(remote,alias);
assert.notEqual(remote,signal);
assert.notEqual(local,remote);
assert.ok(remote instanceof AbortSignal);
port1.close();
port2.close();

const reason = {from:'parent'};
const pending = [once(local,'abort'),once(remote,'abort')];
controller.abort(reason);
assert.equal(signal.reason,reason);
assert.equal(local.aborted,false);
await Promise.all(pending);
assert.notEqual(remote.reason,reason);
assert.deepEqual(remote.reason,reason);
assert.deepEqual(local.reason,reason);
assert.equal(inspect(remote),'AbortSignal { aborted: true }');
const [settled,copy] = structuredClone([remote,remote.reason],{transfer:[remote]});
assert.equal(settled.aborted,true);
assert.equal(settled.reason,copy);
clearTimeout(deadline);
console.log('ok');
