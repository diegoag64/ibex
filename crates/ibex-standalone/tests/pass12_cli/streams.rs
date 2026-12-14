//! @ref LLP 0019.003#47-node-and-web-streams — exercise the actual CLI,
//! including ESM named imports and completion before the process exits.
use super::{ibex_bin, Command, TempDir};

fn check(script: &str, flags: &[&str], stress: bool) {
    let dir = TempDir::new("node_streams");
    std::fs::write(dir.path().join("entry.mjs"), script).unwrap();
    let mut cmd = Command::new(ibex_bin());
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
  registry.register(o,42);
  registry.register(keep,43);
  registry.register(o,44,token);
  registry.register(o,45,token);
  assert.equal(registry.unregister(token),true);
  assert.equal(registry.unregister(token),false);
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
