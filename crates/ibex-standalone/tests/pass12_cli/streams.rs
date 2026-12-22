//! @ref LLP 0019.003#47-node-and-web-streams — exercise the actual CLI,
//! including ESM named imports and completion before the process exits.
use super::{ibex_bin, Command, TempDir};

pub(super) fn check(script: &str, flags: &[&str], stress: bool) {
    let dir = TempDir::new("node_streams");
    std::fs::write(dir.path().join("entry.mjs"), script).unwrap();
    let mut cmd = crate::compat::trusted(Command::new(ibex_bin()));
    if stress {
        cmd.env("IBEX_GC_STRESS", "1");
    }
    let out = cmd
        .current_dir(dir.path())
        .args(flags)
        .arg("entry.mjs")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n");
}

// @ref LLP 0019.003#45-worker-threads — exercise both standalone graph consumers.
#[test]
fn structured_clone_graph_and_buffer_ownership() {
    check(
        r#"
import assert from "node:assert/strict";
import {isAscii, isUtf8} from "node:buffer";
const b = new ArrayBuffer(12), v = new Uint8Array(b,2,6), spare = new ArrayBuffer(1);
v.set([1,2,3,4]);
const root = {v, b, d:new DataView(b,4,2), error:new TypeError("test"), hole:[,42],
  bytes:Buffer.from([1,2]), boxed:Object(42n), m:new Map(), s:new Set()};
root.m.set(root,v);
root.s.add(root);
root.error.cause = root;
const copy = structuredClone(root);
assert.notEqual(copy.b,b);
assert.equal(copy.d.buffer,copy.v.buffer);
v[0] = 9;
assert.equal(copy.v[0],1);

const list = new Set([b,spare]);
const clone = structuredClone(root,{transfer:list});
assert.ok(b.detached && spare.detached);
assert.equal(v.byteLength,0);
assert.equal(clone.v.byteOffset,2);
assert.equal(clone.v[0],9);
assert.equal(clone.d.getUint8(0),3);
assert.equal(clone.d.buffer,clone.b);
assert.equal(clone.m.get(clone),clone.v);
assert.ok(clone.s.has(clone));
assert.equal(clone.error.cause,clone);
assert.equal(clone.bytes.constructor,Uint8Array);
assert.equal(clone.boxed.valueOf(),42n);
assert.ok(!(0 in clone.hole));
for (const validate of [isUtf8,isAscii]) assert.throws(() => validate(b),{code:"ERR_INVALID_STATE"});

const valid = new ArrayBuffer(9,{maxByteLength:16});
const opts = {transfer:[valid]};
assert.equal(structuredClone(valid).maxByteLength,16);
for (const bad of [b, v, () => {}, Promise.resolve(), new Proxy({},{}), Symbol("fail")])
  assert.throws(() => structuredClone({bad},opts),{name:"DataCloneError",code:25});
assert.throws(() => structuredClone({get fail(){ throw Error("failure"); }},opts),/failure/);
assert.throws(() => structuredClone(valid,{transfer:[valid,valid]}),{name:"DataCloneError"});
assert.equal(valid.byteLength,9);
const ex = new DOMException("message","DataCloneError");
const err = structuredClone(ex);
assert.ok(err instanceof DOMException);
assert.equal(err.stack,ex.stack);
assert.equal(err.code,25);
console.log("ok");
"#,
        &[],
        true,
    );
}

#[cfg(feature = "web-fetch")]
#[test]
fn structured_clone_web_streams_and_file() {
    check(
        r#"
import assert from "node:assert/strict";
const f = new File(["test"],"x",{lastModified:123,type:"TEXT/plain"});
const file = structuredClone(f);
assert.ok(file instanceof File);
assert.equal(file.name,"x");
assert.equal(file.lastModified,123);
assert.equal(file.type,"text/plain");
assert.equal(await file.text(),"test");
for (const bad of [new Headers(), new Request("http://localhost/"), new Response(), new FormData()])
  assert.throws(() => structuredClone(bad),{name:"DataCloneError"});
const input = {n:42};
const r = new ReadableStream({start(c){ c.enqueue(input); c.close(); }});
const t = new TransformStream({transform(v,c){ c.enqueue({n:v.n+1}); }});
const received = [];
let done;
// Node's transferred streams do not keep the process alive on their own.
const guard = setTimeout(() => assert.fail("sink did not close"),5000);
const finished = new Promise(resolve => done = resolve);
const w = new WritableStream({write(x){ received.push(x); },close(){ done(); }});
assert.throws(() => structuredClone(t,{transfer:[t,t.readable]}),{name:"DataCloneError"});
const x = structuredClone({r,w,t},{transfer:[r,w,t]});
assert.ok(r.locked && w.locked && t.readable.locked && t.writable.locked);
const reader = x.r.getReader(), obj = (await reader.read()).value;
assert.deepEqual(obj,input);
assert.notEqual(obj,input);
assert.ok((await reader.read()).done);
assert.ok(!r.locked);
const sink = x.t.readable.pipeTo(x.w), writer = x.t.writable.getWriter();
await writer.write(obj);
await writer.close();
await sink;
await finished;
clearTimeout(guard);
assert.deepEqual(received,[{n:43}]);
console.log("ok");
"#,
        &[],
        true,
    );
}

#[cfg(all(feature = "workers", feature = "web-fetch"))]
#[test]
fn structured_clone_worker_marks_and_queued_ports() {
    check(
        r#"
import assert from "node:assert/strict";
import {isUtf8,transcode} from "node:buffer";
import {MessageChannel,receiveMessageOnPort,markAsUncloneable,markAsUntransferable} from "node:worker_threads";
const {port1:a,port2:b} = new MessageChannel();
a.postMessage("pending");
const marked = {};
markAsUncloneable(marked);
assert.throws(() => structuredClone({marked},{transfer:[b]}),{name:"DataCloneError"});
assert.throws(() => a.postMessage({marked}),{name:"DataCloneError"});
const {p,q} = structuredClone({p:b,q:b},{transfer:[b]});
assert.equal(p,q);
assert.equal(receiveMessageOnPort(p).message,"pending");
const shared = new SharedArrayBuffer(8);
const {v,mem} = structuredClone({v:new Int32Array(shared),mem:shared});
assert.notEqual(mem,shared);
assert.equal(v.buffer,mem);
v[0] = 7;
assert.equal(new Int32Array(shared)[0],7);
const bytes = Buffer.from(mem,2,4);
bytes.write("hé!");
assert.equal(bytes.toString(),"hé!");
assert.equal(bytes.toString("utf8",1,3),"é");
assert.equal(transcode(bytes,"utf8","utf16le").toString("utf16le"),"hé!");
assert(isUtf8(bytes));
new Uint8Array(shared)[2] = 255;
assert(!isUtf8(bytes));
const blob = new Blob(["bytes"]);
p.postMessage({blob,again:blob});
const h = receiveMessageOnPort(a).message;
assert.equal(h.blob,h.again);
assert.equal(await h.blob.text(),"bytes");
markAsUntransferable(p);
assert.throws(() => structuredClone(p,{transfer:[p]}),{name:"DataCloneError"});
p.close();
a.close();
console.log("ok");
"#,
        &[],
        true,
    );
}

#[test]
fn stream_construction_gates_demand_and_teardown() {
    check(
        r#"
import assert from 'node:assert/strict';
import {Duplex, Readable} from 'node:stream';
const turn = () => new Promise(resolve => setImmediate(resolve));
for (const mode of ['ready','destroy','fail']) {
  const trace = [];
  const bad = new Error(mode);
  const record = name => err => {
    if (err) assert.equal(err,bad);
    trace.push(name + (err ? '!' : ''));
  };
  const stream = new Duplex({
    construct(done) {
      trace.push('construct');
      if (mode === 'fail') throw bad;
      process.nextTick(() => { trace.push('ready'); done(); });
    },
    read() { trace.push('read'); this.push(null); },
    write(chunk,enc,done) { trace.push('write'); done(); },
    final(done) { trace.push('final'); done(); },
    destroy(err,done) { record('destroy')(err); done(err); }
  });
  for (const name of ['resume','prefinish','finish','end','error','close'])
    stream.on(name,record(name));
  stream.resume();
  stream.write('a',record('written'));
  stream.end(record('ended'));
  if (mode === 'destroy') stream.destroy(bad,record('destroyed'));
  process.nextTick(record('tick'));
  assert.deepEqual(trace,[]);
  await turn();
  assert.equal(trace.join(' '), {
    ready:'construct resume tick ready write final prefinish read written ended finish end destroy close',
    destroy:'construct resume written! ended! tick ready destroy! destroyed! error! close',
    fail:'construct resume tick destroy! written! ended! error! close'
  }[mode]);
}
let setup = false;
const idle = new Readable({construct(cb) { setup = true; cb(); }, read:assert.fail});
await turn();
assert.equal(setup,true);
idle.destroy();
console.log('ok');
"#,
        &[],
        true,
    );
}

#[test]
fn writable_batch_and_callback_order() {
    check(
        r#"
import assert from 'node:assert/strict';
import {Writable} from 'node:stream';
const turn = () => new Promise(resolve => setImmediate(resolve));
const bad = new Error('stop');
for (const mode of ['mixed','async','error']) {
  const trace = [];
  const sink = new Writable({
    highWaterMark:2,
    write(chunk,enc,done) {
      trace.push('write'+chunk);
      if (mode === 'mixed' && String(chunk) !== 'a') done();
      else process.nextTick(done,mode === 'error' ? bad : null);
    },
    final(done) { trace.push('final'); done(); }
  });
  for (const event of ['drain','prefinish','finish','error','close'])
    sink.on(event,() => trace.push(event));
  function callback(name) {
    return function(err) {
      if (name === 'end') assert(Array.isArray(this));
      else assert.equal(this,undefined);
      assert.equal(err,mode === 'error' ? bad : null);
      trace.push(name);
    };
  }
  for (const c of ['a','b','c']) assert.equal(sink.write(c,callback(c)),c === 'a');
  sink.end(callback('end'));
  process.nextTick(() => trace.push('tick'));
  await turn();
  assert.equal(trace.join(' '), {
    mixed:'writea writeb writec a final prefinish tick b c end finish close',
    async:'writea writeb a tick writec b c final prefinish end finish close',
    error:'writea a b c end tick error close'
  }[mode]);
}
let sent = 0, completed = 0;
const batch = new Writable({objectMode:true,write(n,enc,done) { assert.equal(n,sent++); done(); }});
function count(err) { assert.equal(err,null); completed++; }
batch.cork();
batch.cork();
for (let i=0; i<1024; i++) batch.write(i,count);
batch.uncork();
assert.equal(sent,0);
batch.end();
assert.equal(sent,1024);
assert.equal(completed,0);
await turn();
assert.equal(completed,sent);
assert.equal(batch.writableFinished,true);
let entries;
const vector = new Writable({writev(items,done) {
  entries = items.splice(0);
  done();
}});
vector.cork();
let returned = 0;
for (const c of ['a','b']) vector.write(c,function() { assert.equal(this,entries[returned++]); });
vector.end();
process.nextTick(() => {
  assert.equal(returned,2);
  assert.equal(vector.writableFinished,false);
});
await turn();
assert.equal(returned,2);
assert.equal(vector.writableFinished,true);
const trace = [];
const twice = new Writable({final(cb) { process.nextTick(cb); process.nextTick(cb); }});
twice.on('finish',() => trace.push('finish'));
twice.on('error',err => trace.push(err.code));
twice.end();
await turn();
assert.deepEqual(trace,['finish','ERR_MULTIPLE_CALLBACK']);
console.log('ok');
"#,
        &[],
        true,
    );
}

#[test]
fn event_hooks_one_shot_listeners_and_rejected_promises() {
    check(
        r#"
import assert from 'node:assert/strict';
import EventEmitter, {captureRejectionSymbol,errorMonitor} from 'node:events';
import {Writable} from 'node:stream';
const key = Symbol('data');
const lazy = Object.create(EventEmitter.prototype);
lazy.setMaxListeners(0);
for (let i = 0; i < 12; i++) lazy.on('preReady',() => {});
assert.equal(lazy.getMaxListeners(),0);
assert.equal(lazy.listenerCount('preReady'),12);
EventEmitter.init.call(lazy);
assert.equal(lazy.getMaxListeners(),EventEmitter.defaultMaxListeners);
lazy.setMaxListeners(23);
EventEmitter.call(lazy);
assert.equal(lazy.getMaxListeners(),23);
assert.equal(lazy.listenerCount('preReady'),12);
const ee = new EventEmitter({captureRejections:true});
const trace = [];
function once(n) { trace.push(n); }
ee.on('newListener',(type,fn) => {
  if (type === key && fn === once) trace.push('add');
});
ee.on('removeListener',(type,fn) => {
  if (type === key && fn.listener === once) trace.push('remove');
});
ee.on(key,n => { if (n === 1) ee.emit(key,2); });
ee.once(key,once);
assert.equal(ee.rawListeners(key)[1].listener,once);
assert.equal(ee.listeners(key)[1],once);
assert.deepEqual(ee.eventNames(),['newListener','removeListener',key]);
ee.emit(key,1);
assert.deepEqual(trace,['add','remove',2]);
ee.removeAllListeners();
const err = new Error('listener');
ee.on(errorMonitor,e => trace.push(e));
assert.throws(() => ee.emit('error',err),e => e === err);
ee[captureRejectionSymbol] = function(e,type,n) {
  assert.equal(this,ee);
  trace.push(e,type,n);
};
ee.once(key,async () => { throw err; });
ee.emit(key,42);
const sink = new Writable({captureRejections:true});
sink.on('work',async () => { throw err; });
sink.on(errorMonitor,e => trace.push('monitor',e));
sink.on('error',e => trace.push('error',e));
sink.on('close',() => trace.push('close'));
sink.emit('work');
await new Promise(resolve => setImmediate(resolve));
assert.equal(sink.destroyed,true);
assert.deepEqual(trace,['add','remove',2,err,err,key,42,'monitor',err,'error',err,'close']);
console.log('ok');
"#,
        &[],
        true,
    );
}

#[test]
fn manual_read_demand_and_synchronous_iterator_order() {
    check(
        r#"
import assert from 'node:assert/strict';
import {Readable, Writable, Duplex} from 'node:stream';
import {finished} from 'node:stream/promises';
const turn = () => new Promise(resolve => setImmediate(resolve));
const calls = [];
const chunks = ['a',null];
const source = new Readable({objectMode:true,highWaterMark:0,read() {
  calls.push('pull');
  process.nextTick(() => this.push(chunks.shift()));
}});
source.on('readable',() => calls.push('ready'));
source.on('data',value => calls.push(value));
source.on('end',() => calls.push('end'));
source.resume();
assert.equal(source.readableFlowing,false);
await turn();
assert.deepEqual(calls,['pull','ready']);
assert.equal(source.read(),'a');
assert.deepEqual(calls,['pull','ready','a']);
assert.equal(source.read(),null);
await turn();
assert.deepEqual(calls,['pull','ready','a','pull','ready']);
assert.equal(source.read(),null);
await finished(source);
assert.equal(calls.at(-1),'end');

class Bytes extends Readable {
  constructor() {
    super({encoding:'utf8',defaultEncoding:'hex',highWaterMark:1});
    this._chunks = ['f09f','8e89',null];
  }
  _read() { this.push(this._chunks.shift()); }
}
const text = new Bytes();
const received = [];
const hold = () => assert.fail('removed listener');
text.on('readable',hold);
text.on('data',chunk => received.push(chunk));
text.off('readable',hold);
await finished(text);
assert.deepEqual(received,['🎉']);
assert.deepEqual(text._chunks,[]);

const from = Readable.from([1,2,3]);
assert.equal(from.read(),1);
const iter = from.iterator();
const first = iter.next();
const second = iter.next();
assert.equal((await first).value,2);
assert.equal((await second).value,3);
assert.ok((await iter.next()).done);
const ac = new AbortController();
const numbers = Readable.from([1,2,3,4],{signal:ac.signal});
const seen = [];
await assert.rejects(numbers.forEach(n => {
  seen.push(n);
  if (n === 2) ac.abort();
}),{name:'AbortError'});
assert.deepEqual(seen,[1,2]);

const input = new Readable({read() { this.push('x'); this.push(null); }});
const duplex = Duplex.from(input);
let value;
duplex.once('readable',() => { value = duplex.read().toString(); });
await finished(duplex);
assert.equal(value,'x');
const v = new Uint8Array([2]);
new Writable({objectMode:true,write(chunk,enc,cb){
  assert.equal(chunk,v);
  assert.equal(enc,undefined);
  cb();
}}).end(v);
console.log('ok');
"#,
        &[],
        true,
    );
}

#[test]
fn wrap_legacy_producers_and_propagate_errors() {
    check(
        r#"
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {Readable} from 'node:stream';
import {finished} from 'node:stream/promises';
const events = [];
const input = new EventEmitter();
input.pausedCount = function() { return this.count; };
input.count = 0;
input.pause = function() { this.count++; events.push('pause'); };
input.resume = function() { events.push('resume'); this.emit('end'); };
const stream = new Readable({highWaterMark:1,objectMode:true}).wrap(input);
input.emit('data',0);
assert.equal(stream.pausedCount(),1);
assert.deepEqual(events,['pause']);
assert.equal(stream.read(),0);
await finished(stream);
assert.deepEqual(events,['pause','resume']);

const other = new EventEmitter();
const read = new Readable({autoDestroy:false}).wrap(other);
let error;
read.on('error',err => { error = err; });
const expected = new Error('stopped');
other.emit('error',expected);
assert.equal(error,expected);
assert.equal(read.errored,expected);
assert.equal(read.destroyed,false);
read.destroy();
console.log('ok');
"#,
        &[],
        true,
    );
}

#[cfg(feature = "net")]
#[test]
fn http_response_commits_headers_before_flushing_them() {
    check(
        r#"
import assert from 'node:assert/strict';
import {Writable} from 'node:stream';
import {ServerResponse,createServer,get} from 'node:http';

const sent = [];
const wire = new Writable({write(buf,enc,cb) { sent.push(buf); cb(); }});
const resp = new ServerResponse({method:'GET',httpVersionMajor:1,httpVersionMinor:1});
resp.assignSocket(wire);
resp.writeHead(201,{'content-length':3});
assert.equal(resp.headersSent,true);
assert.throws(() => resp.setHeader('x-more','a'),{code:'ERR_HTTP_HEADERS_SENT'});
assert.equal(sent.length,0);
resp.flushHeaders();
assert.equal(sent.length,1);
resp.flushHeaders();
assert.equal(sent.length,2);
assert.equal(sent[1].length,0);
await new Promise(done => resp.end('xyz',done));
assert.equal(Buffer.concat(sent).toString().split('\r\n\r\n')[1],'xyz');
resp.detachSocket(wire);

const guard = setTimeout(() => { throw new Error('stalled response'); },4000);
let pending;
const server = createServer((req,res) => {
  res.writeHead(200,{'Content-Type':'text/plain'});
  if (req.url === '/early') {
    pending = res;
    res.flushHeaders();
  } else res.end('instant');
});
await new Promise(done => server.listen(0,'127.0.0.1',done));
for (const path of ['/early','/now']) {
  const res = await new Promise((resolve,reject) => {
    get({host:'127.0.0.1',port:server.address().port,path},resolve).on('error',reject);
  });
  if (path === '/early') pending.end('later');
  assert.equal(res.headers['transfer-encoding'],'chunked');
  let seen = '';
  for await (const chunk of res) seen += chunk;
  assert.equal(seen,path === '/early' ? 'later' : 'instant');
}
await new Promise(done => server.close(done));
clearTimeout(guard);
console.log('ok');
"#,
        &[],
        true,
    );
}

#[test]
fn pipeline_reuses_sinks_and_settles_after_abort() {
    check(
        r#"
import assert from 'node:assert/strict';
import {Readable, Writable, PassThrough, Duplex, pipeline, finished} from 'node:stream';
import * as promises from 'node:stream/promises';
import {promisify} from 'node:util';

assert.equal(promisify(pipeline),promises.pipeline);
assert.equal(promisify(finished),promises.finished);
const chunks = [];
const dest = new Writable({highWaterMark:1,write(chunk,enc,done) {
  setImmediate(() => { chunks.push(chunk.toString()); done(); });
}});
for (const value of ['one','two']) {
  await promises.pipeline(Readable.from([value]),dest,{end:false});
  assert.equal(dest.writableEnded,false);
  assert.ok(dest.writableLength > 0);
}
dest.end('three');
await promises.finished(dest,{cleanup:true});
assert.deepEqual(chunks,['one','two','three']);

const ac = new AbortController();
const reason = new Error('cancel');
const reader = new Readable({read(){}});
const sink = new Writable({destroy(err,done){ setImmediate(() => done(err)); }});
const cancelled = promises.pipeline(reader,sink,{signal:ac.signal});
ac.abort(reason);
await assert.rejects(cancelled,err => err.code === 'ABORT_ERR' && err.cause === reason);
assert.ok(reader.closed && sink.closed);

const a = new PassThrough();
const b = new Duplex({read(){},write(chunk,enc,done){ done(); }});
const circle = promises.pipeline(a,b,a);
a.end();
await assert.rejects(circle,{code:'ERR_STREAM_PREMATURE_CLOSE'});
const output = new PassThrough();
await promises.pipeline(Readable.from([]),output);
assert.equal(output.destroyed,false);
assert.equal(output.listenerCount('error'),0);
output.destroy();
console.log('ok');
"#,
        &[],
        true,
    );
}

#[test]
fn readable_operators_preserve_order_and_iterator_ownership() {
    check(
        r#"
import assert from 'node:assert/strict';
import {Readable, Duplex} from 'node:stream';
import {pipeline} from 'node:stream/promises';

const input = Readable.from([1,2,3,4]);
const it = input.iterator({destroyOnReturn:false});
assert.equal(it.stream,input);
assert.equal((await it.next()).value,1);
await it.return();
assert.equal(input.destroyed,false);
assert.equal(input.listenerCount('readable'),0);

const gate = Promise.withResolvers();
let active = 0, peak = 0;
const result = await input.map(async n => {
  peak = Math.max(peak,++active);
  if (n === 2) await gate.promise;
  if (n === 3) gate.resolve();
  active--;
  return n * 2;
},{concurrency:2,highWaterMark:0}).toArray();
assert.equal(peak,2);
assert.deepEqual(result,[4,6,8]);
assert.equal(await Readable.from(result).filter(n => n > 4)
  .flatMap(n => [n,n]).drop(1).take(2).reduce((a,b) => a+b),14);

const stage = Duplex.from(async function*(source) {
  for await (const chunk of source) yield chunk.toUpperCase();
});
const word = await pipeline(['a','b'],stage,async source => {
  let text = '';
  for await (const chunk of source) text += chunk;
  return text;
});
assert.equal(word,'AB');
const failure = new Error('consumer failed');
await assert.rejects(pipeline(Readable.from(['x','y']),async source => {
  for await (const chunk of source) throw failure;
}),err => err === failure);
const ac = new AbortController();
const idle = new Readable({read(){}});
const collected = idle.map(() => assert.fail('mapper ran after abort'),{signal:ac.signal}).toArray();
const rejected = assert.rejects(collected,{code:'ABORT_ERR'});
await new Promise(resolve => setImmediate(resolve));
ac.abort();
await new Promise(resolve => setImmediate(resolve));
assert.equal(idle.destroyed,false);
idle.push('late');
await rejected;
assert.equal(idle.destroyed,true);
console.log('ok');
"#,
        &[],
        true,
    );
}

#[cfg(feature = "net")]
#[test]
fn http_stream_destroy_keeps_the_response_and_reports_interruptions() {
    check(
        r#"
import assert from 'node:assert/strict';
import {createServer,request} from 'node:http';
import {destroy} from 'node:stream';

const guard = setTimeout(() => process.exit(2),5000);
const server = createServer((req,res) => {
  if (req.url === '/discard') {
    destroy(req);
    req.on('error',err => assert.equal(err.code,'ABORT_ERR'));
    req.on('close',() => res.end('ok'));
  } else res.write('first');
});
await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
const options = {host:'127.0.0.1',port:server.address().port,method:'POST',agent:false};
const first = await new Promise((resolve,reject) => {
  request({...options,path:'/discard'},resolve).on('error',reject).end('discard me');
});
let body = '';
for await (const chunk of first) body += chunk;
assert.equal(body,'ok');

let req;
const reason = new Error('cancel');
const failure = Promise.withResolvers();
const second = await new Promise(resolve => {
  req = request(options,resolve);
  req.on('error',failure.resolve);
  req.end();
});
const it = second[Symbol.asyncIterator]();
assert.equal((await it.next()).value.toString(),'first');
const next = it.next();
req.destroy(reason);
await assert.rejects(next,{code:'ECONNRESET'});
assert.equal(await failure.promise,reason);
await new Promise(resolve => server.close(resolve));
clearTimeout(guard);
console.log('ok');
"#,
        &[],
        true,
    );
}

#[test]
fn pipe_waits_for_distinct_writers_and_removes_one_connection_at_a_time() {
    check(
        r#"
import assert from 'node:assert/strict';
import {Readable, Writable} from 'node:stream';
import {finished} from 'node:stream/promises';

const fast = [];
const sink = new Writable({highWaterMark:1,write(data,enc,cb) {
  fast.push(data.toString());
  cb();
}});
assert.equal(sink.write('a'),true);
const source = new Readable({read(){}});
source.pipe(sink);
source.pipe(sink);
assert.equal(source._readableState.pipesCount,2);
source.unpipe(sink);
assert.equal(source._readableState.pipesCount,1);
const callbacks = [];
const slow = () => new Writable({highWaterMark:1,write(data,enc,cb){ callbacks.push(cb); }});
const first = slow(), second = slow();
source.pipe(first);
source.pipe(second);
const done = Promise.all([finished(sink),finished(first)]);
source.push('b');
source.push('c');
source.push(null);
await new Promise(resolve => setImmediate(resolve));
assert.deepEqual(fast,['a','b']);
assert.equal(callbacks.length,2);
assert.ok(source.isPaused());
callbacks.shift()();
assert.ok(source.isPaused());
source.unpipe(second);
callbacks.shift()();
second.end();
await new Promise(resolve => setImmediate(resolve));
assert.deepEqual(fast,['a','b','c']);
callbacks.shift()();
await done;
assert.equal(source.listenerCount('data'),0);
assert.equal(second.listenerCount('drain'),0);

const source2 = Readable.from([{},{}]);
const bad = new Writable({write(){ assert.fail('object in byte stream'); }});
const err = new Promise(resolve => bad.once('error', resolve));
let count = 0;
const good = new Writable({objectMode:true,write(data,enc,cb){ count++; cb(); }});
source2.pipe(bad);
source2.pipe(good);
await finished(good);
assert.equal((await err).code,'ERR_INVALID_ARG_TYPE');
assert.equal(count,2);
console.log('ok');
"#,
        &[],
        true,
    );
}

#[test]
fn duplex_half_close_and_destroy_preserve_pending_callbacks() {
    check(
        r#"
import assert from 'node:assert/strict';
import {Readable, Writable, Duplex, PassThrough} from 'node:stream';
import {finished} from 'node:stream/promises';

const received = [];
const d = Duplex({
  allowHalfOpen:false,
  read(){ this.push(null); },
  write(chunk,enc,cb){ received.push(chunk.toString()); process.nextTick(cb); }
});
d.on('end', () => {
  assert.equal(d.writableEnded,false);
  d.write('last');
});
d.resume();
await finished(d);
assert.deepEqual(received,['last']);
assert.ok(d.writableFinished && d.readableEnded);

const pending = [];
const w = new Writable({write(chunk,enc,cb){ setImmediate(cb); }});
w.write('first',err => { assert.ifError(err); pending.push('first'); });
w.write('second',err => {
  assert.equal(err.code,'ERR_STREAM_DESTROYED');
  pending.push('second');
});
const stopped = new Promise(resolve => w.end(resolve));
w.destroy();
assert.equal((await stopped).code,'ERR_STREAM_DESTROYED');
assert.deepEqual(pending,['first','second']);

const boom = new Error('boom');
const r = new Readable({read(){},destroy(err,cb){ cb(boom); }});
const order = [];
r.on('error',err => { assert.equal(err,boom); order.push('error'); });
const close = new Promise(resolve => r.once('close',resolve));
r.destroy(null,err => { assert.equal(err,boom); order.push('callback'); });
assert.equal(r.errored,boom);
assert.deepEqual(order,['callback']);
await close;
assert.deepEqual(order,['callback','error']);
const pass = new PassThrough();
await pass[Symbol.asyncDispose]();
assert.equal(pass.errored.code,'ABORT_ERR');
assert.ok(pass.destroyed);
console.log('ok');
"#,
        &[],
        true,
    );
}

// @ref LLP 0019.003#32-binary-data — include serialization and worker transfer under moving GC.
#[cfg(feature = "workers")]
#[test]
fn node_float16_views_transfer_with_offsets_and_shared_storage() {
    check(
        r#"
import assert from "node:assert/strict";
import {isTypedArray, isUint8Array, isArrayBufferView, isFloat16Array,
  isBigUint64Array, isDataView, isAnyArrayBuffer, isSharedArrayBuffer} from "node:util/types";
import {serialize, deserialize} from "node:v8";
import {inspect} from "node:util";
import {MessageChannel,receiveMessageOnPort} from "node:worker_threads";

const raw = new ArrayBuffer(16);
const a = new Float16Array(raw, 2, 6);
const higher = 1 + 2 ** -11 + 2 ** -52;
a.set([1.5, -0, 2 ** -24, 65520, 1 + 2 ** -11, higher]);
assert.deepEqual([...new Uint16Array(raw)], [0,0x3e00,0x8000,1,0x7c00,0x3c00,0x3c01,0]);
assert.equal(Math.f16round(higher), 1 + 2 ** -10);
assert.equal(a[5], Math.f16round(higher));
assert(Object.is(a[1], -0));
assert.equal(inspect(a.subarray(0,2)), "Float16Array(2) [ 1.5, -0 ]");
assert(isTypedArray(a) && isFloat16Array(a) && isArrayBufferView(a));
assert(isUint8Array(Buffer.alloc(0)) && isBigUint64Array(new BigUint64Array(1)));
assert(!isFloat16Array({[Symbol.toStringTag]:"Float16Array"}));
assert(!isTypedArray(Object.create(Float16Array.prototype)));
const d = new DataView(new ArrayBuffer(6), 1);
assert(isDataView(d) && !isTypedArray(d) && isAnyArrayBuffer(raw));
d.setFloat16(0, -2.5);
d.setFloat16(2, 1.5, true);
assert.equal(d.getUint16(0), 0xc100);
assert.equal(d.getFloat16(0), -2.5);
assert.equal(d.getFloat16(2, true), 1.5);
assert.throws(() => d.getFloat16(4), RangeError);
const s = new Float16Array(new SharedArrayBuffer(12));
s.set(a);
assert(isSharedArrayBuffer(s.buffer) && isAnyArrayBuffer(s.buffer));
assert.deepEqual([...s], [...a]);
const wire = serialize(a.subarray(0,2));
assert.equal(wire.toString("hex"), "ff0f5c0d04003e0080");
assert.deepEqual(deserialize(wire), new Float16Array([1.5, -0]));
const {port1,port2} = new MessageChannel();
Object.defineProperty(a, "constructor", {value:null});
port1.postMessage({a,raw}, [raw]);
const copy = receiveMessageOnPort(port2).message;
assert(isFloat16Array(copy.a));
assert.equal(copy.a.buffer, copy.raw);
assert.equal(copy.a.byteOffset, 2);
assert.deepEqual([...copy.a], [...s]);
assert.equal(raw.byteLength, 0);
port1.close();
port2.close();
console.log("ok");
"#,
        &[],
        true,
    );
}

#[test]
fn readable_preserves_view_boundaries_and_incomplete_characters() {
    check(
        r#"
import assert from 'node:assert/strict';
import { Readable } from 'node:stream';
import { StringDecoder } from 'node:string_decoder';
import { createInterface } from 'node:readline';
const r = new Readable({read(){}});
const src = Uint8Array.from([0,0,65,66,67,68,69,70]);
r.push(new Float16Array(src.buffer, 2, 2));
r.push(new DataView(src.buffer, 6, 2));
r.push('gh');
r.unshift(src.subarray(2, 4));
assert.equal(r.readableLength, 10);
assert.equal(r.read().toString(), 'AB');
assert.equal(r.read(5).toString(), 'ABCDE');
assert.equal(r.read().toString(), 'F');
assert.equal(r.read().toString(), 'gh');
r.setEncoding('utf8');
r.push(Buffer.from([0xe2]));
r.push(Buffer.from([0x82,0xac]));
r.push('x');
r.unshift(Buffer.from('éB'));
assert.deepEqual(r.read(2), Buffer.from('é'));
assert.equal(r.read(), 'B€x');
const objects = new Readable({read(){}, objectMode:true, encoding:"utf16le"});
objects.push(Buffer.from("one", "utf16le"));
objects.push(Buffer.from("two", "utf16le"));
objects.push(null);
assert.equal(objects.read(), "one");
assert.equal(objects.read(), "two");
assert.equal(objects.read(), null);
const d = new StringDecoder();
assert.equal(d.write(Buffer.from([0xf6,0x9b])), '');
assert.equal(d.lastNeed, 2);
assert.equal(d.lastTotal, 4);
assert.equal(d.end(Buffer.of(65)), '\ufffd\ufffdA');
assert.equal(d.end(Buffer.from([0xef,0xbb,0xbf])), '\ufeff');
assert.throws(() => new StringDecoder('bad'), {code:'ERR_UNKNOWN_ENCODING'});
assert.throws(() => d.write(null), {code:'ERR_INVALID_ARG_TYPE'});
const u = new StringDecoder('utf16le');
assert.equal(u.write(Buffer.of(0x3d,0xd8)), '');
assert.equal(u.write(Buffer.of(0x4d)), '');
assert.equal(u.end(Buffer.of(0xdc)), '👍');
assert.equal([u.write(Buffer.of(0x3d)), u.end(Buffer.of(0xd8))].join(''), '\ud83d');
assert.equal(['a','b'].join('\udc00'), 'a\udc00b');
const input = new Readable({read(){}});
const lines = createInterface({input, crlfDelay:Infinity});
input.push(Buffer.of(0xe7,0xbe));
input.push(Buffer.of(0xa4,13));
input.push(Buffer.of(10,65,0xf0));
input.push(null);
const out = [];
for await (const line of lines) out.push(line);
assert.deepEqual(out, ['群','A']);
console.log('ok');
"#,
        &[],
        true,
    );
}

#[cfg(feature = "web-fetch")]
#[test]
fn stream_consumers_decode_across_chunks_and_preserve_views() {
    check(
        r#"
import assert from 'node:assert/strict';
import { Readable, isDisturbed } from 'node:stream';
import { text, buffer, arrayBuffer, bytes, json, blob } from 'node:stream/consumers';
import { isBuiltin } from 'node:module';
assert.ok(isBuiltin('stream/consumers'));
const body = new Uint8Array([12, 240, 159, 140, 141, 13]);
const chunks = () => [body.subarray(1,3), body.subarray(3,5)];
const src = Readable.toWeb(Readable.from(chunks()));
assert.equal(isDisturbed(src),false);
assert.equal(await text(src),'🌍');
assert.equal(isDisturbed(src),true);
assert.equal((await buffer(chunks())).toString(),'🌍');
assert.deepEqual(Array.from(await bytes(chunks())),[240,159,140,141]);
assert.equal((await arrayBuffer(chunks())).byteLength,4);
assert.equal(await (await blob(chunks())).text(),'🌍');
assert.deepEqual(await json(Readable.from(['{"ok":','true}'])),{ok:true});
console.log('ok');
"#,
        &[],
        false,
    );
}

#[cfg(feature = "web-fetch")]
#[test]
fn stream_locks_byob_cancel_and_error() {
    check(
        r#"
import assert from 'node:assert/strict';
import { Readable, Writable, isErrored, addAbortSignal } from 'node:stream';
import { finished } from 'node:stream/promises';
import { text } from 'node:stream/consumers';
const buf = Buffer.from('abc');
const src = Readable.toWeb(Readable.from([buf]), {type:'bytes'});
const reader = src.getReader({mode:'byob'});
const complete = finished(src);
assert.throws(() => Readable.fromWeb(src),{code:'ERR_INVALID_STATE'});
await assert.rejects(text(src),{code:'ERR_INVALID_STATE'});
const { value } = await reader.read(new Uint8Array(5));
assert.deepEqual(Array.from(value),[97,98,99]);
assert.equal(buf.toString(),'abc');
await complete;
assert.equal(src.locked,true);
let reason;
const mapped = Readable.fromWeb(new ReadableStream({cancel(e){ reason = e; }}));
const err = new Error('stop');
const ended = finished(mapped);
mapped.destroy(err);
await assert.rejects(ended, e => e === err);
assert.equal(reason,err);
const ac = new AbortController();
const dest = addAbortSignal(ac.signal,new WritableStream());
const writer = dest.getWriter();
const closed = finished(dest);
ac.abort('stop');
await assert.rejects(closed,{code:'ABORT_ERR'});
await assert.rejects(writer.closed,{name:'AbortError'});
assert.ok(isErrored(dest));
const reject = Writable.toWeb(new Writable({write(chunk,enc,done){ done(err); }})).getWriter();
await assert.rejects(reject.write(buf),e => e === err);
console.log('ok');
"#,
        &[],
        false,
    );
}

#[cfg(feature = "web-fetch")]
#[test]
fn mixed_pipeline_and_duplex_round_trip() {
    check(
        r#"
import assert from 'node:assert/strict';
import { Readable, Duplex, PassThrough } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { text } from 'node:stream/consumers';
import { TransformStream } from 'node:stream/web';
const output = [];
await pipeline(Readable.toWeb(Readable.from(['a','b'])),
  async function* (parts,{signal}) {
    for await (const part of parts) {
      assert.equal(signal.aborted,false);
      yield part.toUpperCase();
    }
  },
  new TransformStream({transform(v,c){c.enqueue(v + '!');}}),
  new WritableStream({write(v){output.push(v);}}));
assert.deepEqual(output,['A!','B!']);
const echo = Duplex.fromWeb(Duplex.toWeb(new PassThrough()));
const collected = text(echo);
echo.end('round trip');
assert.equal(await collected,'round trip');
console.log('ok');
"#,
        &[],
        false,
    );
}

#[cfg(feature = "net")]
#[test]
fn request_type_for_http_adapters() {
    check(
        r#"
import assert from 'node:assert/strict';
import { Http2ServerRequest } from 'node:http2';
import { PassThrough } from 'node:stream';
import { text } from 'node:stream/consumers';
const s = new PassThrough();
const req = new Http2ServerRequest(s,{':method':'POST',':path':'/x',':authority':'local'}, {}, []);
assert.ok(req instanceof Http2ServerRequest);
assert.equal(req.url,'/x');
assert.equal(req.authority,'local');
s.end('content');
assert.equal(await text(req),'content');
assert.ok(req.complete);
console.log('ok');
"#,
        &[],
        false,
    );
}

#[test]
fn response_consumers_can_read_previously_buffered_chunks() {
    check(
        r#"
import assert from 'node:assert/strict';
import { Readable } from 'node:stream';
const r = new Readable({read(){}});
const state = r._readableState;
const unread = () => Array.from(state.buffer).slice(state.bufferIndex || 0).join('');
r.push(Buffer.from('ab'));
r.push(Buffer.from('cd'));
assert.equal(unread(),'abcd');
assert.equal(r.read(3).toString(),'abc');
assert.equal(unread(),'d');
r.once('close',() => {
  assert.ok(state.destroyed && state.closeEmitted);
  console.log('ok');
});
r.destroy();
"#,
        &[],
        false,
    );
}

#[test]
fn silent_warnings_still_notify_listeners() {
    check(
        r#"
process.once('warning', err => console.log(err.message));
process.emitWarning('ok');
"#,
        &["--no-warnings"],
        false,
    );
}

// @ref LLP 0019.003#48-standalone-finalizers — keep both the registry and
// one target reachable until beforeExit, even under forced collection.
#[test]
fn finalizers_run_between_turns_and_honor_unregistration() {
    for stress in [false, true] {
        check(
            r#"
import assert from 'node:assert/strict';
const called = [], keep = {}, token = {};
const registry = new FinalizationRegistry(function (value) {
  'use strict';
  assert.equal(this,undefined);
  called.push(value);
});
(function () {
  const o = {};
  const targets=Array.from({length:64},()=>({}));
  for (const t of targets) registry.register(t,41,t);
  for (const t of targets.reverse()) assert(registry.unregister(t));
  assert.throws(()=>registry.unregister(0), TypeError);
  registry.register(o,42);
  registry.register(keep,43);
  registry.register(o,44,token);
  registry.register(keep,45,token);
  assert.equal(registry.unregister(token),true);
  assert.equal(registry.unregister(token),false);
  registry.register(o,46,token);
  assert(registry.unregister(token));
  assert.throws(() => registry.register(o,o), TypeError);
  assert.throws(() => registry.register(0,'value'), TypeError);
})();
Promise.resolve().then(() => assert.equal(called.length,0));
process.on('beforeExit',() => {
  assert.deepEqual(called,[42]);
  assert.equal(registry.unregister(keep),false);
  console.log('ok');
});
"#,
            &[],
            stress,
        );
    }
}

// @ref LLP 0019.003#49-performance-timeline — observers and overflow
// handling both run outside the code recording entries.
#[test]
fn user_timing_observation_and_resource_overflow() {
    check(
        r#"
import assert from 'node:assert/strict';
import { performance as p, PerformanceObserver, PerformanceMark } from 'node:perf_hooks';
assert.equal(p,globalThis.performance);
const detail = {a:1};
const mark = p.mark('m',{startTime:2,detail});
detail.a = 2;
assert.equal(mark.detail.a,1);
assert.ok(mark instanceof PerformanceMark);
const observed = new Promise(resolve => {
  const observer = new PerformanceObserver((entries,self) => {
    self.disconnect();
    resolve(entries.getEntriesByType('measure'));
  });
  observer.observe({type:'measure'});
});
const measure = p.measure('elapsed',{start:'m',end:9});
assert.equal(measure.duration,7);
p.clearMeasures();
assert.equal((await observed)[0],measure);
assert.equal(p.getEntriesByType('measure').length,0);
p.setResourceTimingBufferSize(1);
const overflow = new Promise(resolve => p.addEventListener('resourcetimingbufferfull',event => {
  p.clearResourceTimings();
  resolve(event.target);
},{once:true}));
const record = p.markResourceTiming;
for (const time of [3,4]) {
  record({startTime:time,endTime:time+1,encodedBodySize:8},'local','fetch',globalThis,'',{},200);
}
assert.equal(await overflow,p);
assert.deepEqual(p.getEntriesByType('resource').map(e => e.startTime),[4]);
console.log('ok');
"#,
        &[],
        false,
    );
}

// @ref LLP 0019.003#52-http-client — output before end and bounded drain after pause.
#[cfg(feature = "zlib")]
#[test]
fn node_zlib_flush_dictionaries_members_and_backpressure() {
    check(
        r#"
import assert from "node:assert/strict";
import { once } from "node:events";
import { promisify } from "node:util";
import { Transform } from "node:stream";
import zlib, { Gzip, Gunzip, crc32, codes, constants, gzipSync,
  gunzipSync, deflateSync, inflateSync, inflateRawSync, deflateRawSync } from "node:zlib";

const slow = Buffer.allocUnsafeSlow(7);
assert(Buffer.isBuffer(slow));
assert.equal(slow.byteOffset,0);
assert.equal(slow.buffer.byteLength,7);
assert(Object.keys(Buffer).includes("allocUnsafeSlow"));

const dictionary = Buffer.from("hello dictionary");
const compressed = deflateSync("hello dictionary!", {dictionary});
assert.equal(inflateSync(compressed,{dictionary}).toString(),"hello dictionary!");
assert.throws(()=>inflateSync(compressed),{code:"Z_NEED_DICT",errno:2});
assert.throws(()=>inflateSync(compressed,{dictionary:Buffer.from("wrong")}),{code:"Z_NEED_DICT"});
const raw = deflateRawSync("hello dictionary!", {dictionary});
assert.equal(inflateRawSync(raw,{dictionary}).toString(),"hello dictionary!");
assert.equal(crc32("456789",crc32("123")),0xcbf43926);
assert.equal(crc32(new DataView(Uint8Array.of(1,97,2).buffer,1,1)),crc32("a"));
assert.equal(codes[constants.Z_BUF_ERROR],"Z_BUF_ERROR");
const member = gzipSync("rain");
assert.equal(zlib.unzipSync(Buffer.concat([member,member])).toString(),"rainrain");
assert.throws(()=>gunzipSync(Buffer.concat([member,member]),{rejectGarbageAfterEnd:true}),
  {code:"ERR_TRAILING_JUNK_AFTER_STREAM_END",name:"TypeError"});
assert.throws(()=>gunzipSync(member.subarray(0,-1)),{code:"Z_BUF_ERROR"});
assert.equal(gunzipSync(member.subarray(0,-1),{finishFlush:constants.Z_SYNC_FLUSH}).toString(),"rain");
assert.throws(()=>gunzipSync(member,{maxOutputLength:3}),{code:"ERR_BUFFER_TOO_LARGE"});
await assert.rejects(promisify(zlib.gunzip)(member,{maxOutputLength:3}),{code:"ERR_BUFFER_TOO_LARGE"});
const {buffer,engine} = await promisify(zlib.gzip)("hello",{info:true});
assert.equal(engine.bytesWritten,5);
assert.equal(gunzipSync(buffer).toString(),"hello");

const zip = new Gzip({level:1,chunkSize:64});
assert(zip instanceof Transform);
const wire = [];
zip.on("data",chunk=>wire.push(chunk));
zip.write("before");
await new Promise((resolve,reject)=>zip.flush(constants.Z_SYNC_FLUSH,err=>err?reject(err):resolve()));
assert.equal(gunzipSync(Buffer.concat(wire),{finishFlush:constants.Z_SYNC_FLUSH}).toString(),"before");
const ended = once(zip,"end");
zip.end(" after");
await ended;
assert.equal(gunzipSync(Buffer.concat(wire)).toString(),"before after");

const unzip = new Gunzip({chunkSize:256,readableHighWaterMark:256});
const output = [];
const block = Buffer.alloc(32768,65);
const packed = gzipSync(block);
assert.throws(()=>gunzipSync(packed,{chunkSize:64,maxOutputLength:block.length-1}),
  {code:"ERR_BUFFER_TOO_LARGE"});
assert.deepEqual(await promisify(zlib.gunzip)(packed,{chunkSize:64,maxOutputLength:block.length}),block);
unzip.end(packed);
await once(unzip,"readable");
assert(unzip.readableLength > 0 && unzip.readableLength <= 256);
const complete = once(unzip,"end");
unzip.on("data",b=>output.push(b));
unzip.resume();
await complete;
assert.deepEqual(Buffer.concat(output),block);
console.log("ok");
"#,
        &[],
        true,
    );
}

#[cfg(feature = "zlib")]
#[test]
fn node_brotli_and_zstd_share_limits_and_flush_through_legacy_streams() {
    check(
        r#"
import assert from "node:assert/strict";
import zlib, {brotliCompressSync,brotliDecompressSync,zstdCompressSync,zstdDecompressSync,
  createBrotliCompress,createBrotliDecompress,createZstdCompress,createZstdDecompress,
  constants as c} from "node:zlib";
import {once} from "node:events";
import {promisify} from "node:util";
import {Stream} from "node:stream";
const dict = Buffer.from("the quick brown fox jumps over the lazy dog. ".repeat(8));
const data = Buffer.from("the quick brown fox jumps over the lazy dog. New line! ".repeat(80));
for (const [encode,decode,zip,unzip,op,params] of [
  [brotliCompressSync,brotliDecompressSync,createBrotliCompress,createBrotliDecompress,
   c.BROTLI_OPERATION_FLUSH,{[c.BROTLI_PARAM_QUALITY]:4}],
  [zstdCompressSync,zstdDecompressSync,createZstdCompress,createZstdDecompress,
   c.ZSTD_e_flush,{[c.ZSTD_c_compressionLevel]:5,[c.ZSTD_c_checksumFlag]:true}],
]) {
  const packed = encode(data,{dictionary:dict,params});
  const {buffer,engine} = decode(packed,{dictionary:dict,chunkSize:64,info:true});
  assert.equal(engine.bytesWritten,packed.length);
  assert(buffer.equals(data));
  assert.throws(()=>decode(packed,{dictionary:dict,maxOutputLength:data.length-1}),
    {code:"ERR_BUFFER_TOO_LARGE"});
  const partial = packed.subarray(0,packed.length-1);
  assert.throws(()=>decode(partial,{dictionary:dict}),{code:"Z_BUF_ERROR"});
  assert.throws(()=>decode(Buffer.concat([packed,packed]),{dictionary:dict,rejectGarbageAfterEnd:true}),
    {name:"TypeError",code:"ERR_TRAILING_JUNK_AFTER_STREAM_END"});
  const source = new Stream();
  source.readable = true;
  const sender = zip({params,chunkSize:64});
  const receive = unzip({chunkSize:64,readableHighWaterMark:64});
  source.pipe(sender).pipe(receive);
  const ready = once(receive,"readable");
  source.emit("data",data);
  sender.flush(op);
  await ready;
  assert(receive.readableLength>0);
  source.emit("end");
  const chunks = await Array.fromAsync(receive);
  assert(Buffer.concat(chunks).equals(data));
}
assert.throws(()=>createZstdCompress({pledgedSrcSize:"20"}),{code:"ERR_INVALID_ARG_TYPE"});
assert.throws(()=>createBrotliCompress({params:{42:1}}),{code:"ERR_BROTLI_INVALID_PARAM"});
await assert.rejects(promisify(zlib.zstdDecompress)(Buffer.from("bad data")),{code:"ZSTD_error_prefix_unknown"});
console.log("ok");
"#,
        &[],
        true,
    );
}

#[cfg(all(feature = "zlib", feature = "web-fetch"))]
#[test]
fn node_web_compression_streams_preserve_view_bounds_and_reject_junk() {
    check(
        r#"
import assert from "node:assert/strict";
import { CompressionStream, DecompressionStream } from "node:stream/web";
assert.equal(CompressionStream,globalThis.CompressionStream);
assert.equal(DecompressionStream,globalThis.DecompressionStream);
assert.throws(()=>new CompressionStream('bad'),{code:"ERR_INVALID_ARG_VALUE"});
for(const format of ["gzip","deflate","deflate-raw","brotli"]) {
  const input = Uint8Array.of(9,1,2,3,4,5,6,7,8,0);
  const stream = new CompressionStream(format);
  const writer = stream.writable.getWriter();
  await writer.write(new DataView(input.buffer,1,4));
  await writer.write(input.buffer.slice(5,9));
  await writer.close();
  const chunks = await Array.fromAsync(stream.readable);
  assert(chunks.every(chunk=>chunk.constructor===Uint8Array));
  const compressed = Buffer.concat(chunks);
  const decoded = new Blob([compressed]).stream().pipeThrough(new DecompressionStream(format));
  const output = await Array.fromAsync(decoded);
  assert(Buffer.concat(output).equals(input.subarray(1,9)));
  const bad = new Blob([compressed,Uint8Array.of(0)]).stream();
  await assert.rejects(Array.fromAsync(bad.pipeThrough(new DecompressionStream(format))),TypeError);
}
console.log("ok");
"#,
        &[],
        true,
    );
}

#[test]
fn array_from_async_iterates_serially_and_closes_on_mapper_failure() {
    check(
        r#"
import assert from 'node:assert/strict';
import { Readable } from 'node:stream';
assert.equal(Array.fromAsync.length,1);
const log = [];
const entries = [Promise.resolve(3),4];
const result = await Array.fromAsync(entries,async function (x,i) {
  log.push(i);
  await Promise.resolve();
  log.push('resolved'+i);
  return this.scale*x;
},{scale:2});
assert.deepEqual(result,[6,8]);
assert.deepEqual(log,[0,'resolved0',1,'resolved1']);
assert.deepEqual(await Array.fromAsync({ 0: Promise.resolve('x'), length:2 }),['x',undefined]);
assert.deepEqual(await Array.fromAsync.call(null,"🌄x"),['🌄','x']);
assert.deepEqual(await Array.fromAsync.call(()=>{},[1,2]),[1,2]);
class Bag { constructor(...args) { this.args=args; } }
const indexed = await Array.fromAsync.call(Bag,{0:7,length:1});
assert.deepEqual(indexed.args,[1]);
assert.equal(indexed[0],7);
assert.equal(indexed.length,1);
const iterable = await Array.fromAsync.call(Bag,[4]);
assert.deepEqual(iterable.args,[]);
assert.equal(iterable[0],4);
let closed = 0, calls = 0;
const source = {
  [Symbol.iterator](){ throw new Error('wrong iterator') },
  [Symbol.asyncIterator](){return this},
  async next(){ return {value:42,done:calls++ > 0} },
  async return(){closed++; return {done:true}},
};
await assert.rejects(Array.fromAsync(source,async () => { throw new Error('mapper') }),/mapper/);
assert.equal(closed,1);
await assert.rejects(Array.fromAsync([1],null),TypeError);
assert.deepEqual(await Array.fromAsync(Readable.from([1,2,3])),[1,2,3]);
console.log("ok");
"#,
        &[],
        true,
    );
}

// @ref LLP 0019.003#52-http-client — keep wire headers and stream decoded frames.
#[cfg(all(feature = "net", feature = "zlib"))]
#[test]
fn fetch_decodes_stacked_frames_and_flushes_before_eof() {
    check(
        r#"
import assert from "node:assert/strict";
import {createServer} from "node:http";
import {once} from "node:events";
import {brotliCompressSync,zstdCompressSync,deflateRawSync,gzipSync,
  createBrotliCompress,createZstdCompress} from "node:zlib";

const data = Buffer.from("Ibex 🌄\n".repeat(32768));
const compressed = new Map([
  ["br",brotliCompressSync(data)],
  ["zstd",zstdCompressSync(data)],
  ["deflate",deflateRawSync(data)],
  ["gzip",gzipSync(data)],
  ["gzip, br",brotliCompressSync(gzipSync(data))],
  ["br, gzip",gzipSync(brotliCompressSync(data))],
  ["future, gzip",gzipSync(data)],
  ["br, br, br, br, br, br",data.subarray(0,3)],
]);
let pending;
const server = createServer((req,res)=>{
  if (req.url==="/headers") return res.end(req.headers["accept-encoding"]);
  if (req.url==="/release") { pending.end("second"); return res.end("ok"); }
  if (req.url.startsWith("/flush/")) {
    const br = req.url==="/flush/br";
    res.setHeader("Content-Encoding",br ? "br" : "zstd");
    pending = br ? createBrotliCompress() : createZstdCompress();
    pending.pipe(res);
    pending.write("first");
    pending.flush();
    return;
  }
  const coding = decodeURIComponent(req.url.slice(1));
  const payload = compressed.get(coding);
  res.writeHead(200,{"Content-Encoding":coding,"Content-Length":payload.length});
  res.write(payload.subarray(0,1));
  setTimeout(()=>res.end(payload.subarray(1)),5);
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const base = "http://127.0.0.1:"+server.address().port;
const get = (path,headers={}) => fetch(base+"/"+path,{headers});
try {
  assert.equal(await (await get("headers",{"Accept-Encoding":"br"})).text(),"br");
  assert.equal(await (await get("headers",{Range:"bytes=10-15"})).text(),"identity");
  assert.equal(await (await get("headers",{Range:"bytes=10-15","Accept-Encoding":"br"})).text(),"br, identity");
  for (const [coding,bytes] of compressed) {
    const promise = get(encodeURIComponent(coding));
    if (coding.split(",").length > 5) { await assert.rejects(promise); continue; }
    const response = await promise;
    assert.equal(response.headers.get("content-encoding"),coding);
    assert.equal(response.headers.get("content-length"),String(bytes.length));
    const body = Buffer.from(await response.arrayBuffer());
    assert(body.equals(coding.startsWith("future") ? bytes : data),coding);
  }
  for(const coding of ["br","zstd"]) {
    const reader = (await get("flush/"+coding)).body.getReader();
    assert.equal(Buffer.from((await reader.read()).value).toString(),"first");
    assert.equal(await (await get("release")).text(),"ok");
    assert.equal(Buffer.from((await reader.read()).value).toString(),"second");
    assert((await reader.read()).done);
  }
  console.log("ok");
} finally {
  server.close();
}
"#,
        &[],
        false,
    );
}

// @ref LLP 0019.003#4-scheduling — reachability follows active observers.
#[test]
fn abort_signal_lifetimes() {
    check(include_str!("../fixtures/abort-lifetime.mjs"), &["--expose-gc"], false);
}

// @ref LLP 0019.003#45-worker-threads — cancellation can arrive after worker startup.
#[cfg(feature = "workers")]
#[test]
fn abort_signal_in_worker_data() {
    check(include_str!("../fixtures/abort-worker.mjs"), &[], true);
}
