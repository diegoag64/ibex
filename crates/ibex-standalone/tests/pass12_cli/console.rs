use super::{Command, TempDir, ibex_bin, run_node_fixture};
use std::fs;

// @ref LLP 0019.003#3-built-in-identity-and-discovery — test runners replace the global for each file.
#[test]
fn console_replacement_keeps_the_module_and_binds_streams() {
    let dir = TempDir::new("console_capture");
    let entry = dir.path().join("capture.mjs");
    fs::write(&entry, r#"
import original, { Console } from 'node:console';
import { Writable } from 'node:stream';
import { channel } from 'node:diagnostics_channel';
import { inspect } from 'node:util';
import assert from 'node:assert/strict';
const output = [], errors = [];
const stream = lines => new Writable({
  write(chunk, enc, cb) { lines.push(String(chunk)); cb(); }
});
const stdout = stream(output), stderr = stream(errors);
assert.equal(console, original);
globalThis.console = new Console({ stdout, stderr, groupIndentation: 3, colorMode: false });
assert.notEqual(original, console);
assert.equal(original.Console, Console);
const { log, warn } = console;
const dc = channel('console.log');
function change(args) { args[1] += 1; }
dc.subscribe(change);
log('item %d', 41);
dc.unsubscribe(change);
console.group('group');
warn('one\ntwo');
console.groupEnd();
console.count('cases');
const custom = { [inspect.custom](depth, opts, fn) {
  assert.equal(fn, inspect);
  return 'custom';
} };
log(custom);
assert.notEqual(inspect(custom, {customInspect:false}), 'custom');
let invoked = false;
const obj = Object.defineProperty({}, inspect.custom, { get() { invoked = true } });
inspect(obj);
assert.equal(invoked, false);
new Console(stdout, stderr).count('cases');
assert.deepEqual(output, ['item 42\n','group\n','cases: 1\n','custom\n','cases: 1\n']);
assert.deepEqual(errors, ['   one\n   two\n']);
const fail = stream([]);
fail.write = () => { throw new Error('write failed') };
new Console(fail).log('ignored');
assert.throws(() => new Console(fail, fail, false).log('propagate'), /write failed/);
globalThis.console = original;
console.log('ok');
"#).unwrap();
    let exe = dir.path().join("capture");
    let build = Command::new(ibex_bin())
        .args(["build", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
        .arg(&entry)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let mut source = Command::new(ibex_bin());
    source.arg(&entry);
    for mut cmd in [source, Command::new(&exe)] {
        let output = cmd.env("IBEX_GC_STRESS", "1").output().unwrap();
        assert!(output.status.success() && output.stderr.is_empty(), "{output:?}");
        assert_eq!(output.stdout, b"ok\n");
    }
}

// @ref LLP 0019.003#32-binary-data — binary delimiters, view bounds and partial writes.
#[test]
fn buffer_search_and_encoding_respect_slice_boundaries() {
    let dir = TempDir::new("binary_frames");
    fs::write(dir.path().join("frames.cjs"), r#"
const assert = require('node:assert/strict');
const head = new Uint8Array([1,2,3,4]).subarray(1,3);
Object.defineProperty(head, 'length', {value:999});
const bytes = Buffer.concat([head,Buffer.from('abcabc')]);
assert.equal(bytes.toString('hex'), '0203616263616263');
assert.equal(bytes.lastIndexOf('abc'), 5);
assert.equal(bytes.lastIndexOf(Buffer.from('abc'), -4), 2);
assert.equal(bytes.indexOf(new Uint8Array([98,99]), 4), 6);
assert.equal(bytes.includes('abc', 3, 7), false);
assert.equal(bytes.indexOf('', 10, 7), 7);
assert.equal(bytes.toString('utf8', -4, 2), '\x02\x03');
assert.equal(bytes.toString('utf8', 0, -1), '');
const part = bytes.subarray(1,5);
assert.equal(part.swap32(),part);
assert.equal(bytes.toString('hex'), '0263626103616263');
assert.throws(()=>bytes.subarray(1).swap16(), {code:'ERR_INVALID_BUFFER_SIZE'});
const fields = Buffer.from('a猫:a猫','ucs2');
assert.equal(fields.indexOf('猫',3,'ucs2'), 2);
assert.equal(fields.lastIndexOf('猫','ucs2'), 8);
assert.equal(fields.write('猫',8,2,'utf8'), 0);
assert.equal(fields.toString('utf16le'), 'a猫:a猫');
assert.equal(Buffer.byteLength('ffxx','hex'), 2);
assert.equal(Buffer.from('ff1x','hex').toString('hex'), 'ff');
assert.throws(()=>Buffer.from('a','bogus'), {code:'ERR_UNKNOWN_ENCODING'});
assert.throws(()=>fields.write('x',11), {code:'ERR_OUT_OF_RANGE'});
const pattern = Buffer.from('a'.repeat(75)+'b');
const body = Buffer.concat([pattern,Buffer.alloc(4096,97),pattern]);
assert.equal(body.lastIndexOf(pattern, body.length - pattern.length - 1),0);
assert.equal(body.indexOf(pattern,1),body.length - pattern.length);
console.log('frames');
"#).unwrap();
    assert_eq!(run_node_fixture(&dir, "frames.cjs", &[]), "frames\n");
}

// @ref LLP 0019.003#32-binary-data — JSON child IPC, element conversions and raw view ranges.
#[test]
fn buffers_round_trip_json_and_copy_selected_elements() {
    let dir = TempDir::new("ipc_bytes");
    fs::write(dir.path().join("ipc.cjs"), r#"
const {serialize,deserialize} = require('node:v8');
const assert = require('node:assert/strict');
const packet = JSON.parse(JSON.stringify(serialize({result:42})));
const copy = Buffer.from(packet);
packet.data.fill(0);
assert.equal(deserialize(copy).result, 42);
assert.equal(Buffer.from({length:2, 0:257, 1:-1}).toString('hex'), '01ff');
const view = new Uint16Array([0,257,514,771]).subarray(1);
assert.equal(Buffer.from(view).toString('hex'), '010203');
const bytes = Buffer.copyBytesFrom(view,1,1);
view.fill(0);
assert.equal(bytes.toString('hex'), '0202');
assert.equal(Buffer.copyBytesFrom(view,9).length, 0);
assert.throws(() => Buffer.copyBytesFrom(view,-1), {code:'ERR_OUT_OF_RANGE'});
console.log('ok');
"#).unwrap();
    assert_eq!(run_node_fixture(&dir, "ipc.cjs", &[]), "ok\n");
}

#[cfg(all(feature = "crypto", feature = "zlib"))]
#[test]
fn compression_and_hashes_consume_view_bytes() {
    let dir = TempDir::new("view_bytes");
    fs::write(dir.path().join("view.cjs"), r#"
const assert = require('node:assert/strict');
const {gzipSync, gunzipSync} = require('node:zlib');
const {createHash, createHmac, timingSafeEqual} = require('node:crypto');
const view = new Uint16Array([7,257,514,8]).subarray(1,3);
const bytes = Buffer.from([1,1,2,2]);
assert.equal(gunzipSync(gzipSync(view)).toString('hex'), bytes.toString('hex'));
for (const make of [() => createHash('sha256'), () => createHmac('sha256','abc')])
  assert.equal(make().update(view).digest('hex'), make().update(bytes).digest('hex'));
assert.ok(timingSafeEqual(bytes, view));
console.log('ok');
"#).unwrap();
    assert_eq!(run_node_fixture(&dir, "view.cjs", &[]), "ok\n");
}
