// @ref LLP 0019.003#41-file-io — path operations own temporary files.
// Caller-owned descriptors and user streams keep independent lifetimes.
import assert from "node:assert/strict";
import fs, {lchmod, lchmodSync} from "node:fs";
import {lchmod as changeLink, opendir, truncate} from "node:fs/promises";
import {once} from "node:events";
import {promisify} from "node:util";

const root = fs.mkdtempSync("file-lifetime-");
const file = root + "/file";
const link = root + "/link";
const invalid = {code:"ERR_INVALID_ARG_TYPE"};
try {
  fs.writeFileSync(file,"abcde");
  const fd = fs.openSync(file,"r+");
  try {
    const one = Buffer.alloc(1);
    fs.readSync(fd,one);
    await promisify(fs.ftruncate)(fd,3);
    fs.readSync(fd,one);
    assert.equal(one.toString(),"b");
    assert.equal(fs.readFileSync(file,"utf8"),"abc");
    fs.ftruncateSync(fd,-1);
    assert.equal(fs.fstatSync(fd).size,0);
    await promisify(fs.truncate)(file,3);
    assert.deepEqual(fs.readFileSync(file),Buffer.alloc(3));
    await truncate(file,-9);
    assert.equal(fs.fstatSync(fd).size,0);
  } finally { fs.closeSync(fd); }

  const handle = await fs.promises.open(file,"r+");
  try {
    await assert.rejects(handle.write("abc",0,"hex"),{code:"ERR_INVALID_ARG_VALUE"});
    await handle.write("abcd",0,"hex");
    const result = await handle.read(null,0,0,0);
    assert.equal(result.buffer.length,16384);
    assert.equal(result.bytesRead,2);
    assert.equal(result.buffer.toString("hex",0,2),"abcd");
    await assert.rejects(handle.read(false),invalid);
    await assert.rejects(() => handle.stat.call({}),{code:"ERR_INTERNAL_ASSERTION"});
  } finally { await handle.close(); }
  assert.throws(() => fs.truncate(file,null),invalid);
  assert.throws(() => fs.truncateSync(link,null),{code:"ENOENT",syscall:"open"});
  await assert.rejects(truncate(file,{}),invalid);
  assert.throws(() => fs.chmodSync(file,"6x0"),{code:"ERR_INVALID_ARG_VALUE"});
  assert.throws(() => fs.chmodSync(file,-1),{code:"ERR_OUT_OF_RANGE"});
  if (process.platform === "darwin") {
    fs.chmodSync(file,"640");
    fs.symlinkSync("file",link);
    lchmodSync(link,"600");
    await promisify(lchmod)(link,0o700);
    await changeLink(link,0o644);
    assert.equal(fs.lstatSync(link).mode & 0o777,0o644);
    assert.equal(fs.statSync(file).mode & 0o777,0o640);
    fs.unlinkSync(link);
  } else if (process.platform === "linux") {
    assert.equal(lchmod,undefined);
    await assert.rejects(changeLink(link,0o600),{code:"ERR_METHOD_NOT_IMPLEMENTED"});
  }

  for (const options of [{write:null,writev:null},{writev:"x"},{write:"x"}]) {
    assert.throws(() => fs.createWriteStream(file,{fs:{...fs,...options}}),invalid);
  }
  const vector = fs.createWriteStream(file,{fs:{...fs,write:null}});
  const finished = once(vector,"close");
  vector.write("o");
  vector.end("ne");
  await finished;
  assert.equal(fs.readFileSync(file,"utf8"),"one");
  for (const create of [fs.createReadStream,fs.createWriteStream]) {
    const events = [];
    const stream = create(file);
    for (const event of ["open","ready","close"]) stream.on(event,() => events.push(event));
    const done = once(stream,"close");
    stream.destroy();
    stream.destroy();
    await done;
    assert.deepEqual(events,["open","ready","close"]);
    assert.equal(stream.fd,null);
  }
  class CustomReader extends fs.ReadStream {
    open() { this.emit("error",new Error("open failed")); }
  }
  const reader = new CustomReader(file);
  const failure = new Promise(resolve => reader.once("error",error => {
    assert.equal(reader.destroyed,true);
    assert.equal(error.message,"open failed");
    reader.once("close",resolve);
  }));
  await failure;

  for (const name of ["a","b","c"]) fs.writeFileSync(root+"/"+name,name);
  const dir = await opendir(root,{bufferSize:3});
  const first = dir.read();
  assert.throws(() => dir.readSync(),{code:"ERR_DIR_CONCURRENT_OPERATION"});
  const names = [(await first).name];
  const second = dir.read();
  const third = dir.readSync();
  names.push((await second).name,third.name);
  const last = dir.read();
  const closing = dir.close();
  names.push((await last).name);
  await closing;
  assert.deepEqual(names.sort(),["a","b","c","file"]);
  await assert.rejects(dir.read(),{code:"ERR_DIR_CLOSED"});
  assert.throws(() => fs.rmSync(root,{recursive:"false"}),invalid);
  assert.throws(() => fs.rmSync(root),{code:"ERR_FS_EISDIR",path:root});
  assert.throws(() => fs.rmdirSync(root,{recursive:true}),{code:"ERR_INVALID_ARG_VALUE"});
  assert(fs.existsSync(file));
} finally { fs.rmSync(root,{recursive:true,force:true}); }
console.log("ok");
