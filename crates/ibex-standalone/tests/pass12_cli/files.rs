//! @ref LLP 0019.003#41-file-io — metadata and ownership in a live filesystem.
use super::{TempDir, ibex_bin, run_node_fixture};
use std::process::Command;

// @ref LLP 0019.003#41-file-io — Blob ranges validate the original file on each read.
#[cfg(feature = "web-fetch")]
#[test]
fn file_blob_ranges_read_on_demand() {
    run_in_file_hosts(
        "file_blob",
        r#"import assert from "node:assert/strict";
import { openAsBlob, writeFileSync, utimesSync, unlinkSync } from "node:fs";
import { pathToFileURL } from "node:url";
const file = "lazy.bin";
assert.throws(() => openAsBlob(file+".missing"), {code:"ERR_INVALID_ARG_VALUE"});
assert.throws(() => openAsBlob(file,{type:42}), {code:"ERR_INVALID_ARG_TYPE"});
const data = "a".repeat(65536) + "bc" + "d".repeat(131072);
writeFileSync(file,data);
assert.throws(() => openAsBlob(file+"/"), {code:"ERR_INVALID_ARG_VALUE"});
assert.throws(() => openAsBlob("no-such-dir/../"+file), {code:"ERR_INVALID_ARG_VALUE"});
const blob = await openAsBlob(pathToFileURL(file), {type:"Text/PLAIN"});
assert(blob instanceof Blob);
assert.equal(blob.type,"Text/PLAIN");
assert.equal(blob.size,data.length);
assert.throws(() => structuredClone(blob), {code:"ERR_INVALID_STATE"});
const middle = blob.slice(60000).slice(5535,5539);
const first = await middle.bytes();
first.fill(0);
assert.equal(await middle.text(),"abcd");
const view = new Uint8Array([33]);
const combined = structuredClone(new Blob(["^",middle,view]));
view.fill(0);
assert.equal(await combined.text(),"^abcd!");
const url = URL.createObjectURL(blob);
const response = await fetch(url,{headers:{Range:"bytes=65535-65538"}});
URL.revokeObjectURL(url);
assert.equal(response.headers.get("content-range"),"bytes 65535-65538/"+data.length);
assert.equal(await response.text(),"abcd");
const reader = blob.stream().getReader();
const chunk = await reader.read();
assert(chunk.value.length > 0 && chunk.value.length < data.length);
writeFileSync(file,"e".repeat(data.length));
utimesSync(file,1000,1000);
const changed = {name:"NotReadableError"};
await assert.rejects(async () => { while (!(await reader.read()).done) {} },changed);
await assert.rejects(combined.text(),changed);
assert.equal(await combined.slice(-1).text(),"!");
writeFileSync(file,"");
const empty = await openAsBlob(Buffer.from(file));
assert.equal(await empty.text(),"");
unlinkSync(file);
await assert.rejects(empty.arrayBuffer(),changed);
console.log("ok");
"#,
    );
}

// @ref LLP 0019.003#32-binary-data — decode byte streams and expose
// the host identity used by DOM clients in source and packaged programs.
#[cfg(feature = "web-fetch")]
#[test]
fn node_text_decoder_streams_and_navigator() {
    run_in_file_hosts(
        "codec",
        r#"import assert from "node:assert/strict";
import {availableParallelism} from "node:os";
assert.ok(navigator instanceof Navigator);
assert.equal(navigator.languages[0],navigator.language);
assert.ok(Object.isFrozen(navigator.languages));
assert.equal(navigator.hardwareConcurrency,availableParallelism());
assert.equal(navigator.userAgent,"Node.js/"+process.versions.node.split(".")[0]);
assert.ok(navigator.platform.length > 0);
assert.throws(() => new Navigator(),{code:"ERR_ILLEGAL_CONSTRUCTOR"});

const latin = new TextDecoder(" LaTin1 ");
assert.equal(latin.encoding,"windows-1252");
assert.equal(latin.decode(Uint8Array.of(128)),"€");
const utf = new TextDecoder("utf-16",{fatal:true});
assert.equal(utf.decode(Uint8Array.of(255),{stream:true}),"");
assert.equal(utf.decode(Uint8Array.of(254,61,216,0),{stream:true}),"");
assert.equal(utf.decode(Uint8Array.of(222,255,254)),"😀\uFEFF");
assert.throws(() => utf.decode(Uint8Array.of(1)),{code:"ERR_ENCODING_INVALID_ENCODED_DATA"});
assert.equal(utf.decode(Uint8Array.of(255,254,65,0)),"A");
assert.throws(() => latin.decode("text"),{code:"ERR_INVALID_ARG_TYPE"});
assert.throws(() => new TextDecoder("bogus"),{code:"ERR_ENCODING_NOT_SUPPORTED"});
const encoded = new ReadableStream({start(c) {
  for (const byte of [27,36,66,36,34,36,36,27,40,66,33]) c.enqueue(Uint8Array.of(byte));
  c.close();
}});
let result = "";
for await (const text of encoded.pipeThrough(new TextDecoderStream("iso-2022-jp")))
  result += text;
assert.equal(result,"あい!");
console.log("ok");
"#,
    );
}

#[cfg(feature = "web-fetch")]
#[test]
fn node_file_handle_web_streams_and_disposable_directories() {
    run_in_file_hosts(
        "web_files",
        r#"import assert from "node:assert/strict";
import {mkdtempDisposableSync, existsSync} from "node:fs";
import {mkdtempDisposable, open, writeFile} from "node:fs/promises";
const base = mkdtempDisposableSync("files-");
const dir = await mkdtempDisposable(base.path + "/data-");
const path = dir.path + "/bytes";
const bytes = Buffer.alloc(32773, 42);
bytes[bytes.length - 1] = 13;
await writeFile(path,bytes);
const source = await open(path);
const controller = new AbortController();
const signal = new Proxy(controller.signal,{get:Reflect.get});
const pending = source.readFile({signal});
controller.abort("stop");
await assert.rejects(pending,{name:"AbortError",cause:"stop"});
await source.close();

const handle = await open(path);
assert.throws(() => structuredClone(handle),{name:"DataCloneError"});
const file = structuredClone(handle,{transfer:[handle]});
assert.equal(handle.fd,-1);
const stream = file.readableWebStream({autoClose:true});
assert.throws(() => structuredClone(file,{transfer:[file]}),{name:"DataCloneError"});
const reader = stream.getReader({mode:"byob"});
const chunks = [];
for (;;) {
  const {done,value} = await reader.read(new Uint8Array(8192));
  if (done) break;
  chunks.push(Buffer.from(value));
}
assert.deepEqual(Buffer.concat(chunks),bytes);
assert.equal(file.fd,-1);
await assert.rejects(file.read(),{code:"EBADF"});

const second = await open(path);
const body = second.readableWebStream();
assert.deepEqual(Buffer.from(await new Response(body).arrayBuffer()),bytes);
assert.throws(() => second.readableWebStream(),{code:"ERR_INVALID_STATE"});
await second.close();
for (const cancel of [true,false]) {
  const current = await open(path);
  const active = current.readableWebStream({autoClose:true}).getReader({mode:"byob"});
  const reading = active.read(new Uint8Array(32));
  await (cancel ? active.cancel() : current.close());
  assert.equal((await reading).done,true);
  await active.closed;
  assert.equal(current.fd,-1);
}
const cwd = process.cwd();
process.chdir(base.path);
try { await dir[Symbol.asyncDispose](); }
finally { process.chdir(cwd); }
assert(!existsSync(dir.path));
base[Symbol.dispose]();
assert(!existsSync(base.path));
console.log("ok");
"#,
    );
}

// @ref LLP 0019.003#41-file-io — keep filters and callbacks on the VM thread.
#[test]
fn copy_trees_in_source_and_packaged_hosts() {
    run_in_file_hosts(
        "copy",
        r#"
import fs, {cp, cpSync} from "node:fs";
import {cp as copy} from "node:fs/promises";
import {promisify} from "node:util";
import {pathToFileURL} from "node:url";
import {resolve} from "node:path";
import assert from "node:assert/strict";

const root = fs.mkdtempSync("stage-");
process.chdir(root);
try {
  fs.mkdirSync("src/sub", {recursive:true});
  fs.mkdirSync("src/omit");
  fs.writeFileSync("src/omit/private", "skip");
  fs.writeFileSync("src/sub/data", Buffer.from([0,255,1]), {mode:0o444});
  fs.utimesSync("src/sub/data", 1500000000, 1500000000);
  fs.symlinkSync("sub/data", "src/link");

  const seen = [];
  await copy(pathToFileURL("src"), pathToFileURL("build/files"), Object.freeze({
    recursive:true, preserveTimestamps:true, verbatimSymlinks:true,
    async filter(src, dest) {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(dest, src.replace(resolve("src"), resolve("build/files")));
      seen.push(src);
      return !src.endsWith("/omit");
    }
  }));
  assert.equal(seen.length, 5);
  assert.equal(fs.existsSync("build/files/omit"), false);
  assert.equal(fs.readlinkSync("build/files/link"), "sub/data");
  assert.deepEqual(fs.readFileSync("build/files/link"), Buffer.from([0,255,1]));
  const stat = fs.statSync("build/files/sub/data");
  assert.equal(stat.mtimeMs, 1500000000000);
  assert.equal(stat.mode & 0o777, 0o444);

  cpSync("src", "out", {recursive:true});
  fs.chmodSync("out/sub/data", 0o644);
  fs.linkSync("out/sub/data", "previous");
  fs.writeFileSync("previous","old");
  cpSync("src", "out", {recursive:true});
  assert.deepEqual(fs.readFileSync("previous"), Buffer.from([0,255,1]));
  await copy("src","out",{recursive:true,verbatimSymlinks:true});
  assert.notEqual(fs.statSync("previous").ino, fs.statSync("out/sub/data").ino);
  cpSync("src","out", {recursive:true,filter:() => true});
  assert.equal(fs.readlinkSync("out/link"), resolve("src/sub/data"));
  await promisify(cp)("src/link", "dereferenced", {dereference:true});
  assert.ok(fs.lstatSync("dereferenced").isFile());
  fs.writeFileSync("saved", "keep");
  await copy("src/sub/data", "saved", {force:false});
  await assert.rejects(copy("src/sub/data","saved",{force:false,errorOnExist:true}),
    {code:"ERR_FS_CP_EEXIST",syscall:"cp",path:"saved"});
  assert.equal(fs.readFileSync("saved","utf8"), "keep");
  assert.throws(() => cpSync("missing","saved",{filter:async () => true}), {code:"ERR_INVALID_RETURN_VALUE"});
  assert.throws(() => cpSync("src","out",{recursive:undefined}), {code:"ERR_INVALID_ARG_TYPE"});
  const stop = Error("stop");
  await assert.rejects(copy("src","skipped",{filter:async () => {throw stop;}}), e => e === stop);
  assert.equal(fs.existsSync("skipped"), false);

  fs.linkSync("saved", "alias");
  assert.throws(() => cpSync("saved","alias"), {code:"ERR_FS_CP_EINVAL"});
  fs.symlinkSync("src", "back");
  await assert.rejects(copy("src","back/missing",{recursive:true}), {code:"ERR_FS_CP_EINVAL"});
  assert.ok(!fs.existsSync("src/missing"));
  const {COPYFILE_EXCL,COPYFILE_FICLONE,COPYFILE_FICLONE_FORCE} = fs.constants;
  await fs.promises.copyFile("saved","clone",COPYFILE_FICLONE);
  await assert.rejects(fs.promises.copyFile("saved","clone",COPYFILE_EXCL),
    {code:"EEXIST",syscall:"copyfile",path:"saved",dest:"clone",message:/saved.* -> .*clone/});
  try {
    cpSync("saved","forced",{mode:COPYFILE_FICLONE_FORCE});
    assert.equal(fs.readFileSync("forced","utf8"), "keep");
  } catch (err) {
    assert.equal(err.syscall, "copyfile");
    assert.ok(["ENOTSUP","ENOTTY","ENOSYS","EXDEV"].includes(err.code));
    assert.equal(fs.existsSync("forced"), false);
  }
  console.log("ok");
} finally {
  process.chdir("..");
  fs.rmSync(root, {recursive:true,force:true});
}
"#,
    );
}

#[test]
fn discover_files_in_source_and_packaged_hosts() {
    run_in_file_hosts(
        "glob",
        r#"import fs, {glob, globSync, Dirent} from "node:fs";
import {glob as discover} from "node:fs/promises";
import {matchesGlob, resolve} from "node:path";
import {pathToFileURL} from "node:url";
import {promisify} from "node:util";
import assert from "node:assert/strict";

const root = fs.mkdtempSync("project-");
process.chdir(root);
try {
  fs.mkdirSync("src/lib", {recursive:true});
  fs.mkdirSync("src/skip");
  for (const name of ["lib/math.ts","lib/math.test.ts","index.js",".hidden.js","skip/bad.js"])
    fs.writeFileSync("src/"+name,"");
  fs.writeFileSync("outside.js","");
  fs.symlinkSync("lib","src/alias");
  fs.symlinkSync("..","src/up");

  const cwd = pathToFileURL("src");
  const opts = Object.freeze({cwd,exclude:["**/skip/**","**/*.test.*"]});
  const expected = ["index.js","lib/math.ts"];
  assert.deepEqual(globSync(["**/*.{js,ts}","index.js"],opts).sort(),expected);
  assert.deepEqual((await promisify(glob)("**/*.@(js|ts)",opts)).sort(),expected);
  assert.deepEqual(globSync("*/",{cwd,exclude:["skip/**"]}),["lib"]);
  assert.deepEqual(globSync("*",{cwd,exclude:["skip/**"]}).sort(),["alias","index.js","lib","skip","up"]);
  const files = [];
  for await (const entry of discover("**/!(*.test).{ts,js}",{...opts,withFileTypes:true})) {
    assert.ok(entry instanceof Dirent && entry.isFile());
    files.push(resolve(entry.parentPath,entry.name));
  }
  assert.deepEqual(files.sort(),expected.map(file=>resolve("src",file)));
  assert.deepEqual(globSync("src/**/*.ts",{followSymlinks:true,exclude:["**/*.test.*"]}).sort(),
    ["src/alias/math.ts","src/lib/math.ts"]);
  assert.deepEqual(globSync("src/**/*.js",{followSymlinks:true,exclude:["**/skip/**"]}),["src/index.js"]);
  assert(matchesGlob("src/lib/test03.js","{src,dist}/**/test{01..05..2}.@(js|ts)"));
  assert(!matchesGlob("src/lib/math.test.js","**/!(*.test).js"));
  assert(!matchesGlob("src/.cache/x.js","**/*.js"));
  assert(matchesGlob("abcc","+(a|*(b|c))"));

  const iter = discover("**",{cwd,exclude() { throw new Error("eager walk"); }});
  assert.equal((await iter.next()).value,".");
  assert((await iter.return()).done);
  assert((await iter.next()).done);
  const stop = new Error("cancel");
  await assert.rejects(promisify(glob)("**",{cwd,exclude() { throw stop; }}),e=>e===stop);
  assert.throws(()=>globSync(["src",42]),{code:"ERR_INVALID_ARG_TYPE"});
  assert.throws(()=>glob("**",{}),{code:"ERR_INVALID_ARG_TYPE"});
  assert.throws(()=>globSync("**",{exclude:"skip"}),{code:"ERR_INVALID_ARG_TYPE"});
  console.log("ok");
} finally {
  process.chdir("..");
  fs.rmSync(root,{recursive:true,force:true});
}
"#,
    );
}

// @ref LLP 0019.003#31-paths — a byte path can outlive a failed Unicode conversion.
#[test]
fn url_conversions_in_source_and_packaged_hosts() {
    run_in_file_hosts("url_paths", r#"
import assert from "node:assert/strict";
import { pathToFileURL, fileURLToPath, fileURLToPathBuffer, urlToHttpOptions,
         domainToASCII, domainToUnicode, format } from "node:url";
const win = {windows:true};
const posix = {windows:false};
const name = "/src/a ~#%[本]\\?.js";
const url = pathToFileURL(name,posix);
assert.equal(url.href,"file:///src/a%20%7E%23%25%5B%E6%9C%AC%5D%5C%3F.js");
assert.equal(fileURLToPath(url,posix),name);
assert.deepEqual(fileURLToPathBuffer(url,posix),Buffer.from(name));
assert.equal(fileURLToPathBuffer("file:///a%FF%2F%0g",posix).toString("hex"),"2f61ff2f253067");
assert.throws(()=>fileURLToPath("file:///a%FF",posix),URIError);
assert.throws(()=>fileURLToPath("file:///a%2fb",posix),err =>
  err.code==="ERR_INVALID_FILE_URL_PATH" && err.input.href === "file:///a%2fb");
assert.throws(()=>fileURLToPath("file:///D:/x%5Cy",win),{code:"ERR_INVALID_FILE_URL_PATH"});
assert.equal(fileURLToPath("file:///D:/x%20y",win),"D:\\x y");
assert.equal(pathToFileURL("\\\\?\\D:\\x y",win).href,"file:///D:/x%20y");
const remote = pathToFileURL("\\\\本.local\\share\\report 1",win);
assert.equal(remote.href,"file://xn--8pv.local/share/report%201");
assert.equal(fileURLToPath(remote,win),"\\\\本.local\\share\\report 1");
assert.throws(()=>fileURLToPath(remote,posix),{code:"ERR_INVALID_FILE_URL_HOST"});
assert.equal(domainToASCII("MÜNCHEN.de"),"xn--mnchen-3ya.de");
assert.equal(domainToUnicode("xn--mnchen-3ya.de"),"münchen.de");
const target = new URL("http://test:p%40ss@xn--mnchen-3ya.de:8100/path?a=b#read");
target.trace = 42;
const opts = urlToHttpOptions(target);
assert.equal(Object.getPrototypeOf(opts),null);
assert.equal(opts.auth,"test:p@ss");
assert.equal(opts.trace,42);
assert.equal(opts.path,"/path?a=b");
assert.equal(format(target,{auth:0,search:false,fragment:"",unicode:true}),"http://münchen.de:8100/path");
console.log("ok");
"#);
}

#[cfg(all(feature = "net", feature = "crypto"))]
#[test]
fn blob_urls_in_source_and_packaged_hosts() {
    run_in_file_hosts("url_blob", r#"
import assert from "node:assert/strict";
import { Blob, resolveObjectURL } from "node:buffer";
import { URL } from "node:url";
const blob = new Blob([new Uint8Array([0,1,2,3,255])],{type:"application/octet-stream"});
const id = URL.createObjectURL(blob);
assert.match(id,/^blob:nodedata:/);
const copy = resolveObjectURL(new URL(id));
assert.notEqual(copy,blob);
assert.equal(copy.size,5);
const full = await fetch(id);
assert.equal(full.url,id);
assert.equal(full.headers.get("content-length"),"5");
assert.equal(full.headers.get("content-type"),blob.type);
assert.throws(()=>full.headers.set("x","1"),TypeError);
assert.deepEqual(await full.arrayBuffer(),await copy.arrayBuffer());
assert.equal((await (await fetch(id,{headers:{Range:"bytes=-2"}})).arrayBuffer()).byteLength,2);
await assert.rejects(fetch(id,{headers:{Range:"bytes=20-"}}),TypeError);
await assert.rejects(fetch(id,{method:"POST"}),TypeError);
const controller = new AbortController();
controller.abort();
await assert.rejects(fetch(id,{signal:controller.signal}),{name:"AbortError"});
const partial = await fetch(new Request(id,{headers:{Range:"bytes=1-3"}}));
URL.revokeObjectURL(id);
assert.equal(partial.status,206);
assert.equal(partial.headers.get("content-range"),"bytes 1-3/5");
assert.deepEqual(new Uint8Array(await partial.arrayBuffer()),new Uint8Array([1,2,3]));
URL.revokeObjectURL(id);
assert.equal(resolveObjectURL(id),undefined);
await assert.rejects(fetch(id),TypeError);
console.log("ok");
"#);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — runtime loads
// only supply missing values, including when the earlier value is empty.
#[test]
fn environment_files_in_source_and_packaged_hosts() {
    run_in_file_hosts("env_files", r#"
import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import proc, { loadEnvFile } from 'node:process';
import util, { parseEnv } from 'node:util';
assert.equal(proc.loadEnvFile,loadEnvFile);
assert.equal(util.parseEnv,parseEnv);
const input = [
  '# NAME=ignored', 'export NAME = first', 'bad row', 'NAME=final # note',
  'EMPTY=', 'A="first\\nsecond"', "B='literal\\n'", 'C=\x60a\n#b\x60',
  '__proto__=data', 'WRAPPED="missing', 'LAST=one=two',
].join('\r\n');
const values = parseEnv(input);
assert.equal(Object.getPrototypeOf(values), null);
assert.equal(values.__proto__, 'data');
assert.equal(values.NAME, 'final');
assert.equal(values.EMPTY, '');
assert.equal(values.A, 'first\nsecond');
assert.equal(values.B, 'literal\\n');
assert.equal(values.C, 'a\n#b');
assert.equal(values.WRAPPED, '"missing');
assert.equal(values.LAST, 'one=two');
assert.equal(parseEnv("export A=''").A, '');
assert.equal(parseEnv("export A=\nNEXT=1")['export A'], '');
assert.throws(() => parseEnv(null), {code:'ERR_INVALID_ARG_TYPE'});
assert.throws(() => loadEnvFile(1), {code:'ERR_INVALID_ARG_TYPE'});
assert.throws(() => loadEnvFile('absent'), {code:'ENOENT',syscall:'open',path:'absent'});
writeFileSync('.env', 'IBEX_TEST_UNSET=abc\nIBEX_TEST_EMPTY=replaced');
process.env.IBEX_TEST_EMPTY = '';
delete process.env.IBEX_TEST_UNSET;
assert.equal(loadEnvFile(), undefined);
assert.equal(process.env.IBEX_TEST_UNSET,'abc');
assert.equal(process.env.IBEX_TEST_EMPTY,'');
writeFileSync('other.env','IBEX_TEST_UNSET=changed');
loadEnvFile(Buffer.from('other.env'));
assert.equal(process.env.IBEX_TEST_UNSET,'abc');
delete process.env.IBEX_TEST_UNSET;
loadEnvFile(pathToFileURL('other.env'));
assert.equal(process.env.IBEX_TEST_UNSET,'changed');
console.log('ok');
"#);
}

// @ref LLP 0019.003#47-node-and-web-streams — apply backpressure in
// both directions and wait for a closed pipeline's final file work.
#[test]
fn compose_file_streams_and_pair_duplex_queues() {
    run_in_file_hosts(
        "compose",
        r#"
import assert from "node:assert/strict";
import {createReadStream, writeFileSync} from "node:fs";
import {once} from "node:events";
import {compose, duplexPair, Readable, Transform, Writable} from "node:stream";
import {finished, pipeline} from "node:stream/promises";
import {setImmediate as tick} from "node:timers/promises";
import {createGunzip, gzipSync} from "node:zlib";

const [client, server] = duplexPair({highWaterMark:1, objectMode:true});
let available = false;
assert.equal(client.write(1, () => { available = true; }), false);
await tick();
assert.equal(available, false);
assert.equal(server.readableLength, 1);
const reply = pipeline(server, async function*(rows) {
  for await (const row of rows) yield 2 * row;
}, server);
const answers = client.toArray();
for (let i = 2; i <= 4; i++) {
  if (!client.write(i)) await once(client, "drain");
}
client.end();
assert.deepEqual(await answers, [2,4,6,8]);
await reply;
assert(available);

const records = [1,2,3,4,5];
writeFileSync("input.gz",gzipSync(JSON.stringify(records)));
const seen = [];
const parser = new Transform({
  readableObjectMode:true,
  transform(data, enc, done) { done(null, data.toString()); },
  destroy(err, done) { this._writableState.errorEmitted = false; done(err); },
});
const input = compose(createReadStream("input.gz"), createGunzip(), parser,
  async function*(rows) {
    let json = "";
    for await (const chunk of rows) json += chunk;
    yield* JSON.parse(json);
  },
  new Writable({objectMode:true, highWaterMark:1, write(n, enc, done) {
    seen.push(n);
    setImmediate(done);
  }}));
assert.equal(input.readable, false);
assert.equal(input.writable, false);
await finished(input);
assert.deepEqual(seen, records);
assert.equal(await Readable.from(records).find(n => n > 2), 3);
const failure = new Error("stopped in the middle");
const bad = Readable.from(records).compose(async function*(values) {
  for await (const n of values) {
    if (n === 3) throw failure;
    yield n;
  }
});
await assert.rejects(bad.toArray(), err => err === failure);

const source = Readable.from(Array.from({length:48}, (_, i) => i));
let aborted;
source.on("error", err => { aborted = err.code; });
const first = source.compose(async function*(values) {
  for await (const n of values) {
    yield n;
    break;
  }
});
await assert.rejects(first.toArray(), {code:"ABORT_ERR"});
assert.equal(aborted, "ABORT_ERR");
console.log("ok");
"#,
    );
}

fn run_in_file_hosts(name: &str, script: &str) {
    run_with_files(name, script, &[]);
}

fn run_with_files(name: &str, script: &str, files: &[(&str, &str)]) {
    let dir = TempDir::new(name);
    for (path, contents) in files {
        std::fs::write(dir.path().join(path), contents).unwrap();
    }
    let entry = dir.path().join(format!("{name}.mjs"));
    let exe = dir.path().join(name);
    std::fs::write(&entry, script).unwrap();
    let build = crate::compat::trusted(Command::new(ibex_bin()))
        .args([
            "build",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
        ])
        .arg(&entry)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let mut source = crate::compat::trusted(Command::new(ibex_bin()));
    source.arg(entry);
    for mut cmd in [source, Command::new(&exe)] {
        let out = cmd
            .current_dir(dir.path())
            .env("IBEX_GC_STRESS", "1")
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, b"ok\n");
    }
}

// @ref LLP 0019.003#6-source-loader — the executable can move after the graph is closed.
#[test]
fn packaged_module_paths_follow_the_executable() {
    use std::fs;
    let dir = TempDir::new("relocate");
    let src = dir.path().join("src");
    let out = dir.path().join("out # é");
    for root in [&src, &out] {
        fs::create_dir_all(root.join("lib")).unwrap();
        fs::write(root.join("lib/data.txt"), "sidecar").unwrap();
    }
    fs::write(src.join("package.json"), "{}").unwrap();
    fs::write(
        src.join("lib/helper.js"),
        r#"const fs = require("node:fs");
const assert = require("node:assert/strict");
const record = module;
assert(record instanceof require("node:module"));
assert.equal(record.require("fs"),fs);
assert.equal(module.loaded, false);
module.exports = dir => {
  assert.equal(module.loaded, true);
  assert.equal(record.require("node:util").types, require("util/types"));
  assert.equal(record.require("util").types.isMap(new Map()),true);
  assert.throws(() => record.require("./missing.cjs"), {code:"MODULE_NOT_FOUND"});
  assert.throws(() => record.require("node:missing"), {code:"ERR_UNKNOWN_BUILTIN_MODULE"});
  assert.equal(module.id, __filename);
  assert.equal(__filename, dir + "/lib/helper.js");
  assert.equal(__dirname, dir + "/lib");
  assert.equal(((__filename) => __filename)("shadow"), "shadow");
  assert.equal(typeof __dirname, "string");
  assert.equal(fs.readFileSync(__dirname + "/data.txt", "utf8"), "sidecar");
  return "import.meta.url import.meta.main";
};"#,
    )
    .unwrap();
    fs::write(
        src.join("main.cjs"),
        r#"const assert = require("node:assert/strict");
assert.equal(require.main, module);
assert.equal(module.constructor, require("node:module"));
assert.equal(module.require("node:assert/strict"),assert);
assert.equal(module.id, ".");
assert.equal(module.filename, __filename);
assert.equal(module.path, __dirname);
assert.equal(__filename, require("node:fs").realpathSync(process.argv[1]));
process.argv[1] = "ignored";
const check = require("./lib/helper.js");
assert.equal(check(__dirname), "import." + "meta.url import." + "meta.main");
console.log("ok");"#,
    )
    .unwrap();
    fs::write(
        src.join("lib/helper.mjs"),
        "export const meta = import.meta;",
    )
    .unwrap();
    fs::write(
        src.join("main.mjs"),
        r#"import assert from "node:assert/strict";
import {realpathSync} from "node:fs";
import {pathToFileURL} from "node:url";
import {meta} from "./lib/helper.mjs";
import check from "./lib/helper.js";
export function main() {
  assert.equal(import.meta.main, true);
  assert.equal(meta.main, false);
  assert.equal(import.meta.filename, realpathSync(process.argv[1]));
  assert.equal(import.meta.url, pathToFileURL(import.meta.filename).href);
  assert.equal(import.meta.resolve("./lib/helper.mjs"), meta.url);
  assert.equal(import.meta.resolve("fs"), "node:fs");
  assert.equal(meta.filename, import.meta.dirname + "/lib/helper.mjs");
  assert.equal(meta.dirname, import.meta.dirname + "/lib");
  assert.equal(check(import.meta.dirname), "import." + "meta.url import." + "meta.main");
  console.log("ok");
}
if (import.meta.main) main();"#,
    )
    .unwrap();
    let mut apps = Vec::new();
    for (name, entry, snapshot) in [
        ("commonjs", "main.cjs", false),
        ("module", "main.mjs", false),
        ("snapshot", "main.mjs", true),
    ] {
        let mut cmd = crate::compat::trusted(Command::new(ibex_bin()));
        cmd.args(["build", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")]);
        if snapshot {
            cmd.arg("--snapshot");
        }
        let exe = src.join(name);
        let build = cmd.arg(src.join(entry)).arg("-o").arg(&exe).output().unwrap();
        assert!(build.status.success(), "{name}: {build:?}");
        fs::rename(exe, out.join(name)).unwrap();
        apps.push(out.join(name));
    }
    fs::remove_dir_all(src).unwrap();
    for app in apps {
        let result = Command::new(&app)
            .current_dir(dir.path())
            .env("IBEX_GC_STRESS", "1")
            .output()
            .unwrap();
        assert!(result.status.success() && result.stderr.is_empty(), "{app:?}: {result:?}");
        assert_eq!(result.stdout, b"ok\n");
    }
}

// @ref LLP 0019.003#47-node-and-web-streams — order errors as well as values in both hosts.
#[test]
fn concurrent_readable_operators() {
    run_in_file_hosts(
        "ordered_streams",
        r#"import assert from "node:assert/strict";
import {Readable} from "node:stream";
const options = {concurrency:2, highWaterMark:0};
const later = Error("second");
const earlier = Error("first");
for (const method of ["map","flatMap","filter","forEach","some","every","find"]) {
  const first = Promise.withResolvers();
  const started = Promise.withResolvers();
  const source = Readable.from([1,2,3]);
  const log = [];
  let calls = 0;
  const result = source[method](value => {
    calls++;
    if (value === 1) return first.promise;
    started.resolve();
    if (method === "filter") throw later;
    return Promise.reject(later);
  },options);
  const read = async () => {
    if (result instanceof Readable) {
      for await (const item of result) log.push(item);
    } else log.push(await result);
  };
  const done = read().catch(err => log.push(err));
  await started.promise;
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(log,[]);
  first.resolve(method === "flatMap" ? [1] : method !== "every");
  await done;
  if (method === "map") assert.deepEqual(log,[true,later]);
  else if (method === "filter" || method === "flatMap") assert.deepEqual(log,[1,later]);
  else if (method === "forEach") assert.deepEqual(log,[later]);
  else assert.deepEqual(log,[method === "find" ? 1 : method === "some"]);
  assert.equal(calls,2);
}
const control = new AbortController();
let observed;
const mapped = Readable.from([1,2]).map(async (n,{signal}) => {
  observed = signal;
  if (n === 1) await new Promise(resolve => setImmediate(resolve));
  throw n === 1 ? earlier : later;
},{...options,signal:control.signal});
await assert.rejects(mapped.toArray(),err => err === earlier);
assert.equal(observed.aborted,false);
control.abort(earlier);
assert.equal(observed.reason,earlier);
const cancelled = Readable.from([1]);
const events = [];
cancelled.on("error",e => events.push(e));
cancelled.on("close",() => events.push("close"));
await assert.rejects(cancelled.reduce(() => assert.fail(),0,{signal:control.signal}),
  e => e === cancelled.errored && e.cause === earlier && e.code === "ABORT_ERR");
assert.deepEqual(events,[cancelled.errored,"close"]);
// The source can fail after starting the first mapper. Deliver its result first.
const reader = new Readable({objectMode:true,read(){}});
const streamError = Error("read failed");
const held = Promise.withResolvers();
const items = [];
const output = reader.map(async n => {
  reader.destroy(streamError);
  await held.promise;
  return n;
},{concurrency:2});
reader.push(7);
const reading = (async () => { for await (const n of output) items.push(n); })();
const rejected = assert.rejects(reading,err => err === streamError);
await new Promise(resolve => setImmediate(resolve));
held.resolve();
await rejected;
assert.deepEqual(items,[7]);
const input = Readable.from([1,2,3]);
assert.deepEqual(await input.take(0).toArray(),[]);
assert.equal(input.destroyed,true);
assert.deepEqual(await Readable.from([1,2,3]).drop(.5).take(1.1).toArray(),[2,3]);
assert.throws(() => Readable.from([]).drop(-.5), RangeError);
for (const method of ["take","drop","some","every"]) {
  const fn = Readable.prototype[method];
  assert.equal(fn.name,method);
  assert.equal(fn.length,1);
  assert.throws(() => new fn(1),{code:"ERR_ILLEGAL_CONSTRUCTOR"});
}
console.log("ok");
"#,
    );
}

// @ref LLP 0006.004#3-json-text--binary-asset-imports — preserve JSON.parse data semantics.
#[test]
fn json_module_data_in_source_and_closed_graphs() {
    let json = format!(
        r#"{}{{"text":"{}","__proto__":{{"x":3}},"a":1,"\u0061":2,
             "\ud800":"\udc01","units":["\ud83d\ude00","\ud800\u0062"]}}"#,
        '\u{feff}', "é界a".repeat(10_000)
    );
    run_with_files(
        "json_data",
        r#"import assert from "node:assert/strict";
import obj from "./meta.json" with {type:"json"};
assert.equal(obj.text.length,30000);
assert.equal(obj.text.slice(-3),"é界a");
assert.equal(Object.getPrototypeOf(obj),Object.prototype);
assert.ok(Object.hasOwn(obj,"__proto__"));
assert.equal(obj.__proto__.x,3);
assert.equal(obj.a,2);
assert.equal(obj[String.fromCharCode(0xd800)].charCodeAt(0),0xdc01);
assert.equal(obj.units[0],"😀");
assert.equal(obj.units[1].charCodeAt(0),0xd800);
assert.equal(obj.units[1][1],"b");
console.log("ok");
"#,
        &[("meta.json", &json)],
    );
}

// @ref LLP 0019.003#6-source-loader — ESM URL identity, CommonJS filename identity and cached attributes.
#[test]
fn node_url_identity_and_json_imports() {
    let dir = TempDir::new("url_identity");
    for (name, src) in [
        ("meta.json", r#"{"v":4}"#),
        ("bad.json", "{bad}"),
        ("child.mjs", "export default 2;"),
        ("mod.mjs", "import v from './child.mjs'; export default [v,import.meta.url];"),
        ("dep.cjs", "module.exports = {name:__filename}"),
        ("ambiguous.js", "module.exports = {name:__filename}"),
        ("main.mjs", r#"import assert from "node:assert/strict";
import {createRequire} from "node:module";
import * as a from "./mod.mjs?a=b/c#d";
import * as b from "./mod.mjs?b";
import * as j from "./meta.json?q" with {type:"json"};
import k from "./meta.json#q" with {type:"json"};
import first from "./dep.cjs?first";
import second from "./dep.cjs?second";
const require = createRequire(import.meta.url);
assert.equal(first,second);
assert.equal(first,require("./dep.cjs"));
assert.ok(first.name.endsWith("/dep.cjs"));
assert.notEqual(a,b);
assert.equal(a.default[0],2);
assert.equal(a.default[1],new URL("./mod.mjs?a=b/c#d",import.meta.url).href);
assert.equal(a,await import("./mod.mjs?a=b/c#d"));
await assert.rejects(import("./mod.mjs?a=b/c#d",{with:{type:"json"}}),
  {code:"ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE"});
const ambiguous = (await import("./ambiguous.js?test")).default;
assert.equal(ambiguous,require("./ambiguous.js"));
assert.ok(ambiguous.name.endsWith("/ambiguous.js"));
assert.notEqual(j.default,k);
assert.equal(j.default.v,4);
const url = "./meta.json?q";
await assert.rejects(import("data:text/css,", {with:{type:"css"}}),
  {code:"ERR_UNKNOWN_MODULE_FORMAT"});
await assert.rejects(import("data:text/css,", {with:{other:"css"}}),
  {code:"ERR_IMPORT_ATTRIBUTE_UNSUPPORTED"});
assert.equal(j,await import(url,{with:{type:"json"}}));
await assert.rejects(import(url),{code:"ERR_IMPORT_ATTRIBUTE_MISSING"});
await assert.rejects(import(url,{with:{type:"json",x:"y"}}),
  {code:"ERR_IMPORT_ATTRIBUTE_UNSUPPORTED"});
assert.throws(() => require("./bad.json"),e => e instanceof SyntaxError && e.message.includes("bad.json"));
console.log("ok");"#),
    ] {
        std::fs::write(dir.path().join(name), src).unwrap();
    }
    assert_eq!(run_node_fixture(&dir, "main.mjs", &[]), "ok\n");
}

// @ref LLP 0019.003#6-source-loader — static import errors must precede entry execution.
#[test]
fn node_json_link_errors() {
    let dir = TempDir::new("json_link_errors");
    let pkg = dir.path().join("node_modules/broken");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("package.json"), "{broken}").unwrap();
    std::fs::write(pkg.join("index.js"), "module.exports = 42").unwrap();
    std::fs::write(dir.path().join("data.json"), r#"{"x":1}"#).unwrap();
    let entry = dir.path().join("main.mjs");
    for (statement, diagnostic) in [
        ("import 'broken'", "ERR_INVALID_PACKAGE_CONFIG"),
        ("import './data.json'", "ERR_IMPORT_ATTRIBUTE_MISSING"),
        ("export {x} from './data.json' with {type:'json'}",
         "'./data.json' does not provide an export named 'x'"),
        ("import './data.json' with {other:'json'}", "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED"),
    ] {
        std::fs::write(&entry, format!("console.log('started'); {statement};")).unwrap();
        let out = crate::compat::trusted(Command::new(ibex_bin())).arg(&entry).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains(diagnostic), "{out:?}");
    }
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — query live OS and VM counters after startup.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn process_resource_and_heap_samples() {
    run_in_file_hosts(
        "process_samples",
        r#"
import assert from 'node:assert/strict';
import {cpuUsage,threadCpuUsage,resourceUsage,availableMemory,constrainedMemory} from 'node:process';
import {getHeapStatistics,getHeapSpaceStatistics} from 'node:v8';
assert.equal(cpuUsage, process.cpuUsage);
for (const sample of [cpuUsage, threadCpuUsage]) {
  const before = sample();
  const diff = sample(before);
  for (const value of [before.user, before.system, diff.user, diff.system])
    assert.ok(Number.isInteger(value) && value >= 0);
  assert.throws(() => sample({user:0}), {code:'ERR_INVALID_ARG_TYPE'});
  assert.throws(() => sample({user:-1,system:0}), {code:'ERR_INVALID_ARG_VALUE'});
}
const cpu = cpuUsage(), usage = resourceUsage();
assert.equal(Object.keys(usage).length, 16);
assert.ok(usage.userCPUTime >= cpu.user && usage.systemCPUTime >= cpu.system);
assert.ok(usage.maxRSS > 0);
for (const value of [availableMemory(), constrainedMemory()])
  assert.ok(Number.isInteger(value) && value >= 0);
const spaces = getHeapSpaceStatistics();
assert.deepEqual(spaces.map(s => s.space_name), ['template_space','new_space','old_space']);
const limit = getHeapStatistics().heap_size_limit;
for (const s of spaces) {
  assert.ok(s.space_used_size >= 0 && s.space_used_size <= s.physical_space_size);
  assert.ok(s.physical_space_size <= s.space_size);
  assert.ok(s.space_available_size >= 0 && s.space_available_size <= limit);
  assert.ok(s.space_available_size + s.space_used_size <= s.space_size);
}
console.log('ok');
"#,
    );
}

// @ref LLP 0019.003#45-worker-threads — query the worker thread without granting process control.
#[cfg(all(feature = "workers", any(target_os = "macos", target_os = "linux")))]
#[test]
fn process_worker_thread_usage() {
    let dir = TempDir::new("worker_samples");
    std::fs::write(
        dir.path().join("cpu.cjs"),
        r#"
const {Worker} = require('node:worker_threads');
const assert = require('node:assert/strict');
const worker = new Worker(`
  const start = process.threadCpuUsage();
  const usage = process.resourceUsage();
  const {user, system} = process.threadCpuUsage(start);
  require('node:worker_threads').parentPort.postMessage([user,system,usage.maxRSS,typeof process.kill]);
`, {eval:true});
worker.on('message', ([user,system,rss,kill]) => {
  assert.ok(user >= 0 && system >= 0 && rss > 0);
  assert.equal(kill, 'undefined');
  console.log('ok');
});
"#,
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "cpu.cjs", &[]), "ok\n");
}

// @ref LLP 0019.003#49-performance-timeline — sampling must never keep a program alive.
#[test]
fn process_ref_protocol_and_delay_histogram() {
    run_in_file_hosts(
        "process_delay",
        r#"
import assert from 'node:assert/strict';
import {ref,unref} from 'node:process';
import {monitorEventLoopDelay} from 'node:perf_hooks';
const timer = setTimeout(() => process.exit(9), 10000);
unref(timer);
assert.equal(timer.hasRef(), false);
ref(timer);
assert.equal(timer.hasRef(), true);
const target = {ref(){assert.fail()}, [Symbol.for('nodejs.ref')](){this.called = true}};
ref(target);
assert.ok(target.called);
assert.throws(() => monitorEventLoopDelay({resolution:'1'}), {code:'ERR_INVALID_ARG_TYPE'});
assert.throws(() => monitorEventLoopDelay({resolution:0}), {code:'ERR_OUT_OF_RANGE'});
const h = monitorEventLoopDelay({resolution:2});
assert.equal(h.record, undefined);
assert.equal(h.enable(), true);
assert.equal(h.enable(), false);
for (let i=0; i<2; ++i) {
  while (!h.count) await new Promise(resolve => setTimeout(resolve, 5));
  assert.ok(h.min > 0 && h.mean >= h.min && h.max >= h.mean);
  assert.ok(h.percentile(90) > 0);
  h.reset();
  assert.equal(h.count, 0);
}
h[Symbol.dispose]();
assert.equal(h.disable(), false);
assert.equal(h.enable(), true);
clearTimeout(timer);
console.log('ok');
"#,
    );
}

// @ref LLP 0019.003#44-child-processes — probe only the child owned by this test.
#[cfg(unix)]
#[test]
fn process_signal_zero_and_termination_by_pid() {
    run_in_file_hosts(
        "process_signal",
        r#"
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {constants} from 'node:os';
import {kill} from 'node:process';
const guard = setTimeout(() => process.exit(9), 10000);
const child = spawn('cat');
const closed = once(child, 'close');
try {
  const ready = once(child.stdout, 'data');
  child.stdin.write('ready');
  await ready;
  assert.ok(child.pid > 0);
  assert.equal(kill(String(child.pid), 0), true);
  assert.throws(() => kill(child.pid + 0.5, 0), {code:'ERR_INVALID_ARG_TYPE'});
  assert.throws(() => kill(child.pid, 'NO_SIGNAL'), {code:'ERR_UNKNOWN_SIGNAL'});
  assert.throws(() => kill(child.pid, 987), {code:'EINVAL', syscall:'kill'});
  assert.equal(kill(child.pid), true);
  assert.deepEqual(await closed, [null,'SIGTERM']);
  assert.throws(() => kill(child.pid, 0), {
    code:'ESRCH', errno:-constants.errno.ESRCH, syscall:'kill', message:'kill ESRCH'
  });
} finally {
  if (child.exitCode === null && !child.signalCode) child.kill();
  clearTimeout(guard);
}
console.log('ok');
"#,
    );
}

// @ref LLP 0019.003#44-child-processes — keep reads and writes independent across stdio slots.
#[cfg(unix)]
#[test]
fn child_stdio_files_extra_outputs_and_shared_writers() {
    run_in_file_hosts(
        "child_stdio",
        r#"
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
const guard = setTimeout(()=>process.exit(9), 15000);
const fd = fs.openSync('log','w+');
try {
  fs.writeSync(fd,'a');
  const r = spawnSync('sh',['-c','printf b; printf c >&2; printf d >&4'],{
    stdio:['ignore',fd,fd,null,fd],timeout:5000,
  });
  assert.equal(r.status,0);
  assert.deepEqual(r.output,[null,null,null,null,null]);
  const c = spawn('sh',['-c','printf e >&3'],{stdio:['ignore','ignore','ignore',fd]});
  assert.deepEqual(c.stdio,[null,null,null,null]);
  assert.deepEqual(await once(c,'close'),[0,null]);
  fs.writeSync(fd,'f');
  assert.equal(fs.readFileSync('log','utf8'),'abcdef');
} finally { fs.closeSync(fd); }

const input = Buffer.alloc(1024*1024,0xf1);
const cmd = ['-c','cat >&5; printf done >&3; printf err >&2'];
const stdio = ['pipe','ignore','pipe','pipe',null,'pipe'];
const r = spawnSync('sh',cmd,{stdio,input,maxBuffer:2*input.length,timeout:5000});
assert.equal(r.status,0);
assert.equal(r.stderr.toString(),'err');
assert.equal(r.output[3].toString(),'done');
assert.equal(r.output[4],null);
assert.ok(r.output[5].equals(input));
const capped = spawnSync('sh',cmd,{stdio,input,maxBuffer:200,timeout:5000});
assert.equal(capped.error.code,'ENOBUFS');

// The producer and this process share the same write end. Only the
// host's own writes should be nonblocking.
const sink = spawn('cat');
const producer = spawn('cat',{stdio:['pipe',sink.stdin,'inherit']});
const chunks = [];
sink.stdout.on('data',b=>chunks.push(b));
const done = once(sink,'close');
const produced = once(producer,'close');
producer.stdin.end(input);
assert.deepEqual(await produced,[0,null]);
sink.stdin.end('!');
assert.deepEqual(await done,[0,null]);
assert.ok(Buffer.concat(chunks).equals(Buffer.concat([input,Buffer.from('!')])));
clearTimeout(guard);
console.log('ok');
"#,
    );
}

#[cfg(all(unix, feature = "net"))]
#[test]
fn fork_duplex_pipes_and_ipc_have_independent_lifetimes() {
    let dir = TempDir::new("fork_stdio");
    std::fs::write(
        dir.path().join("pipes.cjs"),
        r#"
const assert=require("node:assert/strict");
const fs=require("node:fs");
const {fork}=require("node:child_process");
const {Socket}=require("node:net");
const {once}=require("node:events");
const guard=setTimeout(()=>process.exit(9),10000);
if(process.argv[2]==="worker"){
  const first=new Socket({fd:3,allowHalfOpen:true});
  const last=new Socket({fd:6,writable:false});
  assert.equal(last.readyState,"readOnly");
  assert.equal(first.readyState,"open");
  first.on("data",b=>first.write(b));
  first.on("end",()=>first.end("ok"));
  last.setEncoding("utf8");
  let msg="";
  last.on("data",b=>msg+=b);
  last.on("end",()=>{
    process.send({msg});
    clearTimeout(guard);
  });
  fs.writeSync(5,"extra");
  fs.closeSync(5);
}else (async()=>{
  const opts={stdio:["ignore","ignore","pipe","pipe","ipc","pipe","pipe"]};
  const ch=fork(__filename,["worker"],opts);
  ch.stderr.on("data",b=>process.stderr.write(b));
  assert.equal(ch.stdio.length,7);
  assert.equal(ch.stdio[4],null);
  const first=ch.stdio[3];
  assert.ok(first instanceof Socket);
  assert.equal(first.pending,false);
  const pieces=[];
  first.on("data",b=>pieces.push(b));
  const payload=Buffer.alloc(1024*1024,255);
  let side="";
  ch.stdio[5].on("data",b=>side+=b);
  const end=once(ch,"close"),message=once(ch,"message");
  ch.stdio[6].end("check");
  assert.equal(first.write(payload),false);
  await once(first,"drain");
  first.end();
  assert.deepEqual((await message)[0],{msg:"check"});
  assert.deepEqual(await end,[0,null]);
  assert.ok(Buffer.concat(pieces).equals(Buffer.concat([payload,Buffer.from("ok")])));
  assert.equal(side,"extra");
  clearTimeout(guard);
  console.log("ok");
})().catch(e=>{console.error(e);process.exit(1)});
"#,
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "pipes.cjs", &[]), "ok\n");
}

#[cfg(unix)]
#[test]
fn sparse_stdio_preserves_launch_errors() {
    let dir = TempDir::new("exec_error");
    std::fs::write(
        dir.path().join("error.cjs"),
        r#"
const assert=require('node:assert/strict');
const {spawnSync}=require('node:child_process');
for(let fd=3;fd<=18;fd++) {
  const stdio=Array(fd).fill('ignore');
  stdio.push('pipe');
  const result=spawnSync('/no-such-ibex-test-executable',[],{stdio,timeout:3000});
  assert.equal(result.error.code,'ENOENT');
}
console.log('ok');
"#,
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "error.cjs", &[]), "ok\n");
}

#[test]
fn node_unix_process_ids_and_file_ownership() {
    use std::os::unix::fs::MetadataExt;
    let dir = TempDir::new("node_unix");
    let entry = dir.path().join("ownership.cjs");
    std::fs::write(
        &entry,
        r#"const fs = require("fs");
const filename = process.argv[1];
const fd = fs.openSync(filename, "r");
const ids = [process.getuid(), process.getgid(), process.geteuid(), process.getegid()];
ids.push(process.getgroups().includes(process.getegid()));
for (const stat of [fs.statSync(filename), fs.lstatSync(filename), fs.fstatSync(fd)]) {
  ids.push(stat.uid, stat.gid);
}
fs.closeSync(fd);
console.log(ids.join(","));"#,
    )
    .unwrap();
    let meta = std::fs::metadata(&entry).unwrap();
    let pair = format!("{},{}", meta.uid(), meta.gid());
    let (uid, gid, euid, egid) = unsafe {
        (
            libc::getuid(),
            libc::getgid(),
            libc::geteuid(),
            libc::getegid(),
        )
    };
    assert_eq!(
        run_node_fixture(&dir, "ownership.cjs", &[]),
        format!("{uid},{gid},{euid},{egid},true,{pair},{pair},{pair}\n")
    );
}

#[test]
fn node_vectors_preserve_views_positions_and_pending_handle_io() {
    let dir = TempDir::new("fs_vector");
    std::fs::write(
        dir.path().join("main.mjs"),
        r#"
import fs, {readvSync, writevSync} from 'node:fs';
import {open} from 'node:fs/promises';
import {promisify} from 'node:util';
import assert from 'node:assert/strict';
const file = new URL('bytes', import.meta.url);
const h = await open(file, 'w+');
const bytes = Buffer.from('!1234!');
const views = [bytes.subarray(1,3), new DataView(bytes.buffer, bytes.byteOffset+3, 2)];
assert.equal(writevSync(h.fd, views), 4);
const next = await promisify(fs.writev)(h.fd, [Buffer.from('56')]);
assert.equal(next.bytesWritten, 2);
assert.equal(next.buffer[0].toString(), '56');
assert.equal(readvSync(h.fd, [Buffer.alloc(1)]), 0);
const tail = Buffer.from('------');
const dest = [new Uint16Array(tail.buffer, tail.byteOffset, 1), tail.subarray(2)];
const res = await h.readv(dest, 2);
assert.equal(Object.getPrototypeOf(res), null);
assert.equal(res.buffers, dest);
assert.equal(res.bytesRead, 4);
assert.equal(tail.toString(), '3456--');
const single = await h.read({length:1, position:3n});
assert.equal(single.buffer[0], 52);
const fresh = await open(file);
const shifted = Buffer.from('----');
assert.equal((await fresh.read(shifted, 1)).bytesRead, 3);
assert.equal(shifted.toString(), '-123');
await fresh.close();
await assert.rejects(h.read(Buffer.alloc(2), {position:2n**63n-2n}), {code:'ERR_OUT_OF_RANGE'});
const empty = [];
let sync = true;
const waiting = promisify(fs.readv)(h.fd, [Buffer.alloc(1)], 1);
const reply = new Promise((resolve,reject) => fs.writev(h.fd, empty, (err,n,b) => {
  assert(!sync);
  assert.equal(n, 0);
  assert.equal(b, empty);
  if (err) reject(err); else resolve();
}));
sync = false;
await reply;
assert.equal((await waiting).buffers[0].toString(), '2');
const started = h.writev([Buffer.from('a'),Buffer.from('bc')], 1);
const closing = h.close();
assert.equal((await started).bytesWritten, 3);
await closing;
assert.equal(h.fd,-1);
await assert.rejects(h.readv(dest), {code:'EBADF'});
assert.equal(fs.readFileSync(file, 'utf8'), '1abc56');
console.log('ok');
"#,
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "main.mjs", &[]), "ok\n");
}

// @ref LLP 0019.003#41-file-io — initialize legacy receivers, including
// streams that signal open and failure from their own callbacks.
#[test]
fn legacy_file_stream_subclasses_resume_queued_io() {
    run_in_file_hosts(
        "legacy_file_streams",
        r#"
import fs from 'node:fs';
import assert from 'node:assert/strict';
import {once} from 'node:events';
function legacy(Base) {
  function Wrapper(path, options) { Base.apply(this, arguments); }
  Wrapper.prototype = Object.create(Base.prototype);
  Wrapper.prototype.open = function() {
    fs.open(this.path, this.flags, this.mode, (err,fd) => {
      if (err) { this.destroy(); this.emit('error',err); return; }
      this.fd = fd;
      this.emit('open',fd);
    });
  };
  return Wrapper;
}
const Writer = legacy(fs.WriteStream), Reader = legacy(fs.ReadStream);
assert.equal(fs.FileWriteStream,fs.WriteStream);
assert.equal(fs.FileReadStream,fs.ReadStream);
assert.notEqual(fs.createWriteStream,fs.WriteStream);
assert.notEqual(fs.createReadStream,fs.ReadStream);
const out = new Writer("pack");
const closed = once(out,"close");
out.write("ab");
out.end("cd");
await closed;
assert.equal(out.bytesWritten,4);
assert.equal(out.fd,null);
const input = new Reader("pack",{encoding:"utf8",highWaterMark:2});
let text = "";
input.on("data", data => { text += data; });
await once(input,"close");
assert.equal(text,"abcd");
assert.equal(input.bytesRead,4);
const missing = new Reader("absent");
const err = once(missing,"error");
const done = new Promise(resolve=>missing.once("close",resolve));
assert.equal((await err)[0].code,"ENOENT");
await done;
class Derived extends fs.WriteStream {}
const derived = new Derived("pack");
assert(derived instanceof Derived && derived instanceof fs.WriteStream);
derived.end("ok");
await once(derived,"close");
assert.equal(fs.readFileSync("pack","utf8"),"ok");
console.log("ok");
"#,
    );
}

#[test]
fn node_file_streams_retry_partial_vectors_and_close_after_flush() {
    let dir = TempDir::new("fs_stream");
    std::fs::write(
        dir.path().join("main.mjs"),
        r#"
import fs from 'node:fs';
import {open} from 'node:fs/promises';
import {once} from 'node:events';
import assert from 'node:assert/strict';
const file = new URL('batch', import.meta.url);
fs.writeFileSync(file, '----------');
const calls = [];
const writer = fs.createWriteStream(file, {flags:'r+', start:1, flush:true, fs:{
  open:fs.open, close:fs.close, fsync:fs.fsync,
  writev(fd, chunks, pos, cb) {
    calls.push(pos);
    if (calls.length === 1) return cb(Object.assign(new Error(), {code:'EAGAIN'}), 0, chunks);
    const part = Buffer.concat(chunks).subarray(0,3);
    fs.write(fd, part, 0, part.length, pos, (e,n) => cb(e,n,chunks));
  }
}});
const closed = once(writer, 'close');
writer.cork();
writer.write('ab');
writer.write('cdefg');
writer.end('h');
await closed;
// Node 26.7.0 advances by the batch size on this custom stream and overwrites data.
assert.deepEqual(calls, [1,1,4,7]);
assert.equal(writer.bytesWritten, 8);
assert.equal(writer.fd, null);
assert.equal(fs.readFileSync(file,'utf8'), '-abcdefgh-');
const owner = await open(file);
const input = owner.createReadStream({autoClose:false});
let count = 0;
for await (const chunk of input) {
  assert(chunk.buffer.byteLength < 65536);
  count += chunk.length;
}
assert.equal(count, 10);
await owner.close();
const borrowed = await open(file);
const stream = borrowed.createReadStream();
const ended = once(stream, 'close');
await borrowed.close();
await ended;
assert(stream.destroyed);
// An overridden destroyed getter can flip before the open reply arrives.
let closes = 0;
const halt = fs.createWriteStream(file, {flags:'r+', fs:{
  open:fs.open, write:fs.write,
  close(fd, cb) { closes++; fs.close(fd,cb); }
}});
const stopped = new Promise(resolve => {
  halt.on('error', e => assert.equal(e.code,'ERR_STREAM_DESTROYED'));
  halt.once('close', resolve);
});
Object.defineProperty(halt, 'destroyed', {get:() => true});
halt.end('dropped');
await stopped;
assert.equal(closes, 1);
assert.equal(halt.fd, null);
assert.equal(halt.bytesWritten, 0);
const err = Object.assign(new Error('storage'), {code:'EIO'});
const fsync = fs.fsync;
let attempted;
fs.fsync = (fd, cb) => { attempted = fd; process.nextTick(cb, err); };
try {
  await assert.rejects(new Promise((resolve,reject) => {
    fs.writeFile(file, 'abc', {flush:true}, e => e ? reject(e) : resolve());
  }), {code:'EIO'});
  assert.throws(() => fs.fstatSync(attempted), {code:'EBADF'});
} finally { fs.fsync = fsync; }
fs.writeFileSync(file, 'one\r\n\ntwo', {flush:true});
const lines = [];
const reader = await open(file);
for await (const line of reader.readLines({highWaterMark:2})) lines.push(line);
await reader.close();
assert.deepEqual(lines, ['one','','two']);
console.log('ok');
"#,
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "main.mjs", &[]), "ok\n");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn node_statfs_reports_number_and_bigint_capacity() {
    let dir = TempDir::new("fs_space");
    std::fs::write(
        dir.path().join("main.mjs"),
        r#"
import {statfsSync, statfs} from 'node:fs';
import {statfs as space} from 'node:fs/promises';
import assert from 'node:assert/strict';
const file = new URL(import.meta.url);
const info = statfsSync(file);
const raw = await space(file, {bigint:true});
assert.equal(raw.constructor,info.constructor);
for (const key of ['type','bsize','frsize','blocks','bfree','bavail','files','ffree']) {
  assert.equal(typeof info[key], 'number');
  assert.equal(typeof raw[key], 'bigint');
}
assert(info.bsize > 0 && info.blocks > 0 && info.bavail <= info.blocks);
assert.equal(BigInt(info.bsize),raw.bsize);
await assert.rejects(space(new URL('missing',file)), {code:'ENOENT',syscall:'statfs'});
statfs(file, (err, result) => {
  assert.ifError(err);
  assert.equal(info.type,result.type);
  console.log('ok');
});
"#,
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "main.mjs", &[]), "ok\n");
}

#[test]
fn ownership_on_paths_open_files_and_dangling_symlinks() {
    let dir = TempDir::new("ownership");
    std::fs::write(
        dir.path().join("main.mjs"),
        r#"
import {chown, chownSync, fchownSync, lchownSync, writeFileSync, symlinkSync, statSync} from 'node:fs';
import {chown as setOwner, lchown, open} from 'node:fs/promises';
import assert from 'node:assert/strict';
const path = new URL('file',import.meta.url), link = new URL('link',import.meta.url);
writeFileSync(path,'abc');
const {uid,gid} = statSync(path);
chownSync(path,uid,gid);
await setOwner(path,-1,gid);
await new Promise((resolve,reject)=>chown(path,uid,-1,e=>e?reject(e):resolve()));
const handle = await open(path,'r+');
const fd = handle.fd;
fchownSync(fd,-1,0xffffffff);
await handle.chown(uid,gid);
assert.equal((await handle.stat()).uid,uid);
assert.equal((await handle.stat()).gid,gid);
await handle.close();
assert.throws(()=>fchownSync(fd,-1,-1),{code:'EBADF'});
symlinkSync('no-target',link);
lchownSync(link,-1,-1);
await lchown(link,uid,gid);
await assert.rejects(setOwner(link,uid,gid),{code:'ENOENT',syscall:'chown'});
assert.throws(()=>chownSync(path,2**32,-1),{code:'ERR_OUT_OF_RANGE'});
assert.throws(()=>chownSync(path,-1,'0'),{code:'ERR_INVALID_ARG_TYPE'});
console.log('ok');
"#,
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "main.mjs", &[]), "ok\n");
}

#[test]
fn node_unix_timestamps_preserve_symlinks_and_open_files() {
    let dir = TempDir::new("utimes");
    std::fs::write(
        dir.path().join("times.mjs"),
        r#"
import { utimesSync, lutimesSync, statSync, lstatSync, futimesSync } from "node:fs";
import { open, rename, symlink, utimes, lutimes, writeFile } from "node:fs/promises";
import assert from "node:assert/strict";
const file = process.argv[2];
const link = file + ".link";
await writeFile(file,"a");
await symlink(file,link);
utimesSync(file,new Date(1024000),"2048.25");
lutimesSync(link,3030,3030);
assert.equal(statSync(link).mtimeMs,2048250);
assert.equal(lstatSync(link).mtimeMs,3030000);
await utimes(link,4096,4096);
await lutimes(link,5000,5000);
assert.equal(statSync(file).mtimeMs,4096000);
assert.equal(lstatSync(link).mtimeMs,5000000);
const fd = await open(file,"r");
await rename(file,file + ".renamed");
await writeFile(file,"replacement");
futimesSync(fd.fd,6000,6000);
assert.equal((await fd.stat()).mtimeMs,6000000);
await fd.utimes(new Date(1099511627776),2208988800);
await fd.close();
const before = statSync(file+".renamed");
assert.equal(before.atimeMs,1099511627776);
assert.equal(before.mtimeMs,2208988800000);
assert.notEqual(statSync(file).mtimeMs,before.mtimeMs);
assert.throws(()=>utimesSync(file,NaN,0),{code:"ERR_INVALID_ARG_TYPE"});
await assert.rejects(utimes(file+".missing",1,2),{code:"ENOENT",syscall:"utime"});
console.log("ok");
"#,
    )
    .unwrap();
    let file = dir.path().join("payload");
    assert_eq!(
        run_node_fixture(&dir, "times.mjs", &[file.to_str().unwrap()]),
        "ok\n"
    );
}

#[test]
fn file_operations_and_stream_lifetimes() {
    run_in_file_hosts("file_lifetime", include_str!("../fixtures/file-lifetime.mjs"));
}
