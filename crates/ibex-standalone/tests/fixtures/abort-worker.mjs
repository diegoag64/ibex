import {transferableAbortController} from 'node:util';
import {Worker} from 'node:worker_threads';
import assert from 'node:assert/strict';
import {once} from 'node:events';
const source = transferableAbortController();
const worker = new Worker(`
const {parentPort,workerData} = require('node:worker_threads');
const {signal,alias} = workerData;
if (!(signal instanceof AbortSignal) || signal !== alias || signal.aborted) throw Error('bad signal');
signal.onabort = () => {
  parentPort.postMessage(signal.reason);
  parentPort.close();
};
parentPort.on('message', () => {});
parentPort.postMessage('ready');
`,{eval:true,workerData:{signal:source.signal,alias:source.signal},transferList:[source.signal]});
const exit = once(worker,'exit');
const deadline = setTimeout(()=>{ throw Error('worker timeout'); },60000);
assert.deepEqual(await once(worker,'message'),['ready']);
source.abort({code:17});
assert.deepEqual(await once(worker,'message'),[{code:17}]);
assert.deepEqual(await exit,[0]);
clearTimeout(deadline);
console.log('ok');
