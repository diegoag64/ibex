use super::{TempDir, check_node_entry, ibex_bin};

// @ref LLP 0019.003#32-binary-data — check external signatures as well as round trips.
#[test]
fn verify_package_metadata_and_round_trip_key_objects() {
    let dir = TempDir::new("key-objects");
    let entry = dir.path().join("metadata.mjs");
    std::fs::write(
        &entry,
        r#"import assert from "node:assert/strict";
import {KeyObject, Sign, Verify, createSign, createVerify, sign, verify, generateKeyPairSync,
        createPublicKey, createPrivateKey, createSecretKey} from "node:crypto";
import {isKeyObject} from "node:util/types";
import {Writable} from "node:stream";
const data = Buffer.from("!sample@1.0.0:fixture?").subarray(1,-1);
// Public SPKI and signatures generated independently by Node v26.7.0 and v26.14.0.
for (const [der,b64] of [
 ["MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEEkhfrBd3SVygAO0L4Xba/LW/Q/IUg0RJONbFhUbkWpn+S0Z/vqi4yktZoLgpAQjLFG1VSBQN9xYvaS2L+yOcaA==",
  "MEUCIEdGUGQUePPH1bL4pDJTG4ZWr92UKmG7+hbfjh73h6G0AiEAr5vTjKIfEe1FWV3+GtoH3vuhnYeoOpd2I5Fijmuy7Iw="],
 ["MHYwEAYHKoZIzj0CAQYFK4EEACIDYgAESYXi00wBCaw2o7rbVEOAw/rlvlJvlaJ+lAYVjF6UrAYopnB/Ho4PdAilfuPKI7Sf/c9vGyWu+/jnMybL9Iy6NHKK69I1nonDALyiqbTcdfqiqzJRXOEa5xRCFS/GVYTg",
  "MGYCMQDuTnX4o3blEV+NxZyYXrFJAkqzFa0WW2x1r0F61lzg0Yr1IaQVoYUpLrWyXhBkF8QCMQDUvMorBLxTvjYzk/b0Y0FljoS0SlkCYcnZIcqM2/GQa0ws2BFYBEtXaYg4mxMWoOk="],
 ["MCowBQYDK2VwAyEAXWz2w6BxqP8TetcBnnPxvx3QN4i02YXzHQBHeeT0rTs=",
  "geEFZrAX92VoJ9FbKYGuKIw7zy16hTJV+ef+uJYY/hMLe+P1fYnYi7p3k/0J2VeXBm6dfOE+c6Kq+fU5q6XgCg=="]
]) {
  const raw = Buffer.from(der,"base64"), sig = Buffer.from(b64,"base64");
  const pk = createPublicKey({key:raw,format:"der",type:"spki"});
  raw.fill(0);
  const exported = pk.export({type:"spki",format:"der"});
  assert.equal(exported.toString("base64"),der);
  exported.fill(0);
  assert.ok(verify(undefined,data,{key:pk},sig));
  assert.equal(verify(null,data.subarray(1),pk,sig),false);
  assert.equal(verify(null,data,pk,sig.subarray(1)),false);
  if (pk.asymmetricKeyType === "ec") {
    const stream = createVerify("SHA256");
    assert.ok(stream instanceof Verify && stream instanceof Writable);
    stream.write(data);
    stream.end();
    assert.ok(stream.verify(pk.export({type:"spki",format:"pem"}),b64,"base64"));
  } else {
    assert.throws(()=>verify("sha256",data,pk,sig),{code:"ERR_OSSL_INVALID_DIGEST"});
  }
}
for (const [type,namedCurve] of [["ec","prime256v1"],["ec","secp384r1"],["ed25519"]]) {
  const {publicKey:pk,privateKey:sk} = generateKeyPairSync(type,{namedCurve});
  assert.ok(isKeyObject(pk) && sk instanceof KeyObject);
  assert.equal(sk.type,"private");
  assert.equal(pk.type,"public");
  assert.equal(pk.asymmetricKeyType,type);
  assert.equal(pk.asymmetricKeyDetails.namedCurve,namedCurve);
  assert.equal(sk.equals(pk),false);
  assert.equal(createSecretKey(data).equals(sk),false);
  assert.ok(createPublicKey(sk).equals(pk));
  assert.throws(()=>createPublicKey(pk),{code:"ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE"});
  const jwk = pk.export({format:"jwk"});
  assert.equal(jwk.d,undefined);
  assert.ok(createPublicKey({format:"jwk",key:jwk}).equals(pk));
  assert.ok(createPrivateKey({format:"jwk",key:sk.export({format:"jwk"})}).equals(sk));
  const opts = {format:"der",type:"pkcs8"};
  const privateDer = sk.export(opts);
  // Node encodes Ed25519 as PKCS#8 v1 without a public key field.
  if (type === "ed25519") {
    assert.equal(privateDer.length,48);
    assert.equal(privateDer.subarray(0,16).toString("hex"),"302e020100300506032b657004220420");
  }
  assert.ok(createPrivateKey({...opts,key:privateDer}).equals(sk));
  assert.throws(()=>sk.export({...opts,cipher:"unsupported",passphrase:"fixture"}));
  assert.ok(verify(null,data,pk,sign(null,data,sk)));
  if (namedCurve) {
    const writer = createSign("sha384");
    assert.ok(writer instanceof Sign && writer instanceof Writable);
    writer.update(data.subarray(0,3)).end(data.subarray(3));
    const dsaEncoding = "ieee-p1363";
    const sig = writer.sign({key:sk.export({format:"pem",type:"sec1"}),dsaEncoding});
    assert.equal(sig.length,namedCurve === "prime256v1" ? 64 : 96);
    assert.ok(verify("sha384",data,{key:pk,dsaEncoding},sig));
    assert.equal(verify("sha384",data,pk,sig),false);
  }
}
console.log("verified");"#,
    )
    .unwrap();
    check_node_entry(&entry, "verified\n");
}

#[test]
fn asynchronous_signatures_capture_bytes_and_context() {
    let dir = TempDir::new("async-signatures");
    let entry = dir.path().join("callbacks.cjs");
    std::fs::write(
        &entry,
        r#"const assert = require("node:assert/strict");
const {generateKeyPair,sign,verify} = require("node:crypto");
const {AsyncLocalStorage} = require("node:async_hooks");
const context = new AsyncLocalStorage();
let sync = true;
context.run("request",()=>generateKeyPair("ed25519",(err,pub,priv)=>{
  assert.ifError(err);
  assert.equal(sync,false);
  assert.equal(context.getStore(),"request");
  const data = Buffer.from("!message?").subarray(1,-1);
  sign(null,data,priv,(err,sig)=>{
    assert.ifError(err);
    assert.equal(context.getStore(),"request");
    verify(null,Buffer.from("message"),pub,sig,(err,valid)=>{
      assert.ifError(err);
      assert.equal(context.getStore(),"request");
      assert.equal(valid,true);
      const {promisify} = require("node:util");
      const opts = {namedCurve:"prime256v1",
        publicKeyEncoding:{format:"pem",type:"spki"},privateKeyEncoding:{format:"jwk"}};
      const pair = promisify(generateKeyPair)("ec",opts);
      opts.publicKeyEncoding.format = "der";
      pair.then(({publicKey,privateKey})=>{
        assert.match(publicKey,/BEGIN PUBLIC KEY/);
        assert.equal(privateKey.crv,"P-256");
        console.log("signed");
      });
    });
    sig.fill(0);
  });
  data.fill(0);
}));
sync = false;"#,
    )
    .unwrap();
    check_node_entry(&entry, "signed\n");
}

#[test]
fn node_random_fill_respects_view_bounds() {
    let dir = TempDir::new("random");
    let entry = dir.path().join("fill.cjs");
    std::fs::write(
        &entry,
        r#"const assert = require("node:assert/strict");
const {randomFillSync, randomFill, getRandomValues, hash} = require("node:crypto");
assert.equal(hash("sha256", Buffer.from("!abc?").subarray(1,4)), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
assert.equal(hash("sha1", "abc", {outputEncoding:"buffer"}).toString("hex"), "a9993e364706816aba3e25717850c26c9cd0d89d");
const bytes = Buffer.alloc(80, 42);
const words = new Uint16Array(bytes.buffer, bytes.byteOffset + 4, 36);
const untouched = Buffer.alloc(8, 42);
assert.equal(randomFillSync(words, 2, 32), words);
assert.ok(bytes.subarray(0, 8).equals(untouched));
assert.ok(bytes.subarray(-8).equals(untouched));
assert.ok(!bytes.subarray(8, 72).equals(Buffer.alloc(64, 42)));
assert.throws(() => randomFillSync(words, 1, 36), {code:"ERR_OUT_OF_RANGE"});
const view = new DataView(bytes.buffer, bytes.byteOffset + 8, 64);
let sync = true;
randomFill(view, 1, 60, (err, target) => {
  assert.equal(err, null);
  assert.equal(sync, false);
  assert.equal(target, view);
  assert.ok(bytes.subarray(0, 8).equals(untouched));
  assert.ok(bytes.subarray(-8).equals(untouched));
  assert.equal(getRandomValues(words), words);
  console.log("filled");
});
sync = false;"#,
    )
    .unwrap();
    check_node_entry(&entry, "filled\n");
}

// @ref LLP 0019.003#32-binary-data — the same digest state backs both APIs.
#[test]
fn digests_copy_stream_and_snapshot_key_bytes() {
    let dir = TempDir::new("digest");
    let entry = dir.path().join("digest.mjs");
    std::fs::write(
        &entry,
        r#"import assert from "node:assert/strict";
import {Transform, PassThrough} from "node:stream";
import {isKeyObject} from "node:util/types";
import {Hash, Hmac, createHash, createHmac, hash, createSecretKey, KeyObject} from "node:crypto";
const bytes = Buffer.from("!abc?");
const data = new DataView(bytes.buffer, bytes.byteOffset + 1, 2);
const h = createHash("sha3-256").update(data);
const copy = h.copy();
assert(h instanceof Hash && h instanceof Transform && copy instanceof Hash);
bytes.fill(0);
assert.equal(copy.update("c").digest("hex"), "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532");
assert.deepEqual(h.update("d").digest("buffer"), hash("sha3-256","abd","buffer"));
assert.throws(() => h.copy(), {code:"ERR_CRYPTO_HASH_FINALIZED"});
assert.throws(() => h.update("oops"), {code:"ERR_CRYPTO_HASH_FINALIZED"});
assert.throws(() => h.digest(), {code:"ERR_CRYPTO_HASH_FINALIZED"});
assert.throws(() => createHash("unsupported"), /Digest method not supported/);
assert.throws(() => createHash("sha1",{outputLength:2}),{code:"ERR_OSSL_EVP_NOT_XOF_OR_INVALID_LENGTH"});
const xof = createHash("shake128",{outputLength:0});
assert.equal(xof.copy({outputLength:5}).digest("hex"),"7f9c2ba4e8");
assert.equal(xof.digest().length,0);
const original = Buffer.from("key");
const key = createSecretKey(original);
original.fill(0);
key.export().fill(0);
assert(isKeyObject(key) && key instanceof KeyObject && key.type === "secret");
assert(!isKeyObject(Object.create(KeyObject.prototype)));
assert.equal(key.symmetricKeySize,3);
assert(key.equals(createSecretKey("6b6579","hex")));
assert.deepEqual(key.export({format:"jwk"}), {kty:"oct", k:"a2V5"});
const mac = createHmac("sha256",key);
assert(mac instanceof Hmac && mac instanceof Transform);
mac.update("Te").update("st");
assert.equal(mac.digest("hex"), "e323936763556d3576f7c8b4b92b49cb8827aa0dc8450fe223344db11ed4e743");
assert.deepEqual(mac.digest(),Buffer.alloc(0));
const source = new PassThrough();
const dest = source.pipe(createHash("sha256")).setEncoding("hex");
dest.once("data", result => {
  assert.equal(result, hash("sha256","abc"));
  assert.equal(dest.digest("hex"),result);
  console.log("digest ok");
});
source.write("a");
source.end("bc");"#,
    )
    .unwrap();
    check_node_entry(&entry, "digest ok\n");
}

#[test]
fn key_derivation_copies_inputs_and_preserves_the_submitting_context() {
    let dir = TempDir::new("derive");
    let entry = dir.path().join("derive.cjs");
    std::fs::write(
        &entry,
        r#"const assert = require("node:assert/strict");
const {AsyncLocalStorage,createHook,executionAsyncResource} = require("node:async_hooks");
const {pbkdf2, pbkdf2Sync, hkdf, hkdfSync, createSecretKey} = require("node:crypto");
const context = new AsyncLocalStorage();
const jobs = [];
const hook = createHook({init(id,type,trigger,owner) {
  if (type === "PBKDF2REQUEST" || type === "DERIVEBITSREQUEST") jobs.push(owner);
}}).enable();
const view = Buffer.from("!abc?").subarray(1,4);
const key = createSecretKey(view);
const salt = Buffer.from("xyz");
const pass = "3bd912945664fa975de4a136";
const derived = "cb86db3e9679aa18a551b70d73c693b8";
assert.equal(pbkdf2Sync(view,salt,3,12,"sha256").toString("hex"),pass);
assert.equal(Buffer.from(hkdfSync("sha256",key,salt,view,16)).toString("hex"),derived);
assert.throws(() => pbkdf2(view,salt,0,12,"sha256",()=>{}),{code:"ERR_OUT_OF_RANGE"});
assert.throws(() => hkdf("sha256",key,salt,view,8161,()=>{}),{code:"ERR_CRYPTO_INVALID_KEYLEN"});
assert.throws(() => hkdfSync("sha256",key,salt,Buffer.alloc(1025),2),{code:"ERR_OUT_OF_RANGE"});
assert.deepEqual(jobs.map(o => o.constructor.name),["PBKDF2Job","HKDFJob"]);
let sync = true;
let calls = 0;
function check(err, value, format, expected) {
  assert(!sync);
  assert.equal(err,null);
  assert.equal(this,executionAsyncResource());
  assert.equal(this,jobs[format === "hkdf" ? 3 : 2]);
  assert.equal(context.getStore(),format);
  assert(format === "hkdf" ? value instanceof ArrayBuffer : Buffer.isBuffer(value));
  assert.equal(Buffer.from(value).toString("hex"),expected);
  if (++calls === 2) { hook.disable(); console.log("derived"); }
  assert(calls <= 2);
}
context.run("pbkdf2",()=>pbkdf2(view,salt,3,12,"sha256",function(e,v){check.call(this,e,v,"pbkdf2",pass)}));
context.run("hkdf",()=>hkdf("sha256",key,salt,view,16,function(e,v){check.call(this,e,v,"hkdf",derived)}));
assert.equal(new Set(jobs).size,4);
view.fill(0);
salt.fill(0);
sync = false;"#,
    )
    .unwrap();
    check_node_entry(&entry, "derived\n");
}

// @ref LLP 0019.003#32-binary-data — the memory threshold includes two
// scratch blocks. Preserve the job and its original bytes across GC.
#[test]
fn scrypt_validates_before_submission_and_keeps_the_async_owner() {
    let dir = TempDir::new("scrypt");
    let entry = dir.path().join("derive.mjs");
    std::fs::write(
        &entry,
        r#"import assert from 'node:assert/strict';
import { AsyncLocalStorage, createHook, executionAsyncResource } from 'node:async_hooks';
import crypto, { scrypt, scryptSync } from 'node:crypto';
import { promisify } from 'node:util';
assert.equal(crypto.scrypt, scrypt);
assert.equal(crypto.scryptSync, scryptSync);
assert.equal(scrypt.length, 4);
assert.equal(scryptSync.length, 3);
const options = { N:16, r:1, p:1, maxmem:2432 };
let owner, sync = true, count = 0;
const hook = createHook({init(id,type,trigger,resource) {
  if (type === 'SCRYPTREQUEST') { owner = resource; count++; }
}}).enable();
const expected = '16e1e6d260d90c9256fd35ed875408b7e6ccc0bb837ac83a1a15fe567d505e6f';
const input = new Uint8Array([0,97,98,99,0]);
const pass = new DataView(input.buffer,1,3);
const salt = Buffer.from('!xyz!').subarray(1,4);
assert.equal(scryptSync(pass,salt,32,options).toString('hex'),expected);
assert.deepEqual(scryptSync('','',-0,options),Buffer.alloc(0));
assert.throws(() => scryptSync('','',1,{N:3}),{code:'ERR_CRYPTO_INVALID_SCRYPT_PARAMS'});
assert.throws(() => scryptSync('','',1,{p:0,parallelization:1}),{code:'ERR_INCOMPATIBLE_OPTION_PAIR'});
assert.throws(() => scryptSync('','',1,{maxmem:2**53}),{code:'ERR_OUT_OF_RANGE'});
assert.throws(() => scrypt('','',1,{...options,maxmem:2431},()=>{}),
              {code:'ERR_CRYPTO_INVALID_SCRYPT_PARAMS',message:/030000AC:.*memory limit exceeded/});
assert.throws(() => scrypt('','',1,{N:3},null),{code:'ERR_INVALID_ARG_TYPE'});
const store = new AsyncLocalStorage();
assert.equal(count,2);
store.run('request', () => {
  scrypt(pass,salt,32,{cost:16,blockSize:1,parallelization:1,maxmem:2**52},function(err,result) {
    assert.equal(err,null);
    assert.equal(sync,false);
    assert.equal(store.getStore(),'request');
    assert.equal(this,owner);
    assert.equal(executionAsyncResource(),owner);
    assert.equal(owner.constructor.name,'ScryptJob');
    assert.equal(count,3);
    assert(Buffer.isBuffer(result));
    assert.equal(result.toString('hex'),expected);
    hook.disable();
    promisify(scrypt)('','',4).then(bytes => {
      assert.equal(bytes.toString('hex'),'d72c87d0');
      console.log('scrypt ok');
    });
  });
});
input.fill(0);
salt.fill(0);
sync = false;"#,
    )
    .unwrap();
    check_node_entry(&entry, "scrypt ok\n");
}

// @ref LLP 0019.003#32-binary-data — consume only the shared view during update.
#[cfg(feature = "workers")]
#[test]
fn hash_consumes_a_shared_slice_before_the_caller_reuses_it() {
    super::check_source(
        "digest.cjs",
        r#"const assert = require('node:assert/strict');
const {hash,createHash} = require('node:crypto');
const input = new SharedArrayBuffer(5);
new Uint8Array(input).set([0,97,98,99,255]);
const expected = hash('sha256','abc');
assert.equal(hash('sha256',new DataView(input,1,3)),expected);
const h = createHash('sha256').update(Buffer.from(input,1,3));
new Uint8Array(input).fill(0);
assert.equal(h.digest('hex'),expected);
console.log('shared');"#,
        "shared\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — only the source worker profile
// provides shared memory. Copy it before returning from scrypt().
#[cfg(feature = "workers")]
#[test]
fn scrypt_snapshots_shared_buffers_before_the_caller_reuses_them() {
    super::check_source(
        "shared.cjs",
        r#"const assert = require('node:assert/strict');
const {scrypt,scryptSync} = require('node:crypto');
const input = new SharedArrayBuffer(3);
const salt = new SharedArrayBuffer(3);
new Uint8Array(input).set([97,98,99]);
new Uint8Array(salt).set([120,121,122]);
const opts = {N:16,r:1,p:1};
const expected = '16e1e6d260d90c9256fd35ed875408b7';
assert.equal(scryptSync(input,salt,16,opts).toString('hex'),expected);
scrypt(input,salt,16,opts,(err,bytes) => {
  assert.equal(err,null);
  assert.equal(bytes.toString('hex'),expected);
  console.log('shared');
});
new Uint8Array(input).fill(0);
new Uint8Array(salt).fill(0);"#,
        "shared\n",
    );
}

// @ref LLP 0019.003#32-binary-data — match Node's per-update output and
// final authentication decision, including across moving collections.
#[test]
fn aes_ciphers_match_vectors_and_chunk_boundaries() {
    let dir = TempDir::new("node_aes");
    let entry = dir.path().join("aes.mjs");
    std::fs::write(
        &entry,
        r#"
import assert from "node:assert/strict";
import {Cipheriv,Decipheriv,createCipheriv,createDecipheriv,createSecretKey,
        getCiphers,getCipherInfo} from "node:crypto";
import {Transform} from "node:stream";

// NIST AES-GCM single-block vector.
const zero = Buffer.alloc(16);
const gcm = "aes-128-gcm";
const a = createCipheriv(gcm,zero,zero.subarray(0,12));
assert.throws(() => a.getAuthTag(),{code:"ERR_CRYPTO_INVALID_STATE"});
assert.equal(a.update(zero).toString("hex"),"0388dace60b6a392f328c2b971b2fe78");
assert.equal(a.final().length,0);
assert.equal(a.getAuthTag().toString("hex"),"ab6e47d42cec13bdf53a67b21257bddf");
assert.throws(() => a.final(),{code:"ERR_CRYPTO_INVALID_STATE"});
assert.throws(() => createCipheriv(gcm,zero,Buffer.alloc(0)),{code:"ERR_CRYPTO_INVALID_IV"});
assert.throws(() => createCipheriv(gcm,zero.subarray(1),zero),{code:"ERR_CRYPTO_INVALID_KEYLEN"});
assert.throws(() => createCipheriv(gcm,zero,zero,{authTagLength:11}),{code:"ERR_CRYPTO_INVALID_AUTH_TAG"});
assert.throws(() => createCipheriv("no-such-cipher",zero,zero),{code:"ERR_CRYPTO_UNKNOWN_CIPHER"});

// Fixed test fixtures from Node v26.7.0. Include a non-96-bit GCM IV,
// multiple AAD chunks and text split in the middle of a Unicode scalar.
const raw = Buffer.from("ff000102030405060708090a0b0c0d0e0fff","hex");
const key = createSecretKey(new DataView(raw.buffer,raw.byteOffset+1,16));
const iv = Buffer.alloc(16,27);
const text = "café 🥐  and a long line";
const data = Buffer.from(text);
for (const [mode,expected] of [
  ["gcm","uzHAByOIwnkKOxsvd9Gh5qaRNp3MNVLc5qj6"],
  ["ctr","FUfC9Z3tC4GsbYeUvxZKPXPuBhBHaDzRjqlO"],
  ["cbc","XvwNqGaOU4I2eOuRzswqdURBZalk/pnBT7sIxLPqfvU="],
  ["ecb","gljcxXb1s2D19zWUz3CETpACIhVqJJcivPWoNBjwZG4="]
]) {
  const name = "aes-128-"+mode;
  const nonce = mode === "ecb" ? null : iv;
  const opts = mode === "gcm" ? {authTagLength:12} : {};
  assert.ok(getCiphers().includes(name));
  const info = getCipherInfo(name);
  assert.equal(info.mode,mode);
  assert.equal(info.keyLength,16);
  assert.deepEqual(getCipherInfo(info.nid),info);
  const enc = createCipheriv(name,key,nonce,opts);
  const dec = new Decipheriv(name,key,nonce,opts);
  assert.ok(enc instanceof Cipheriv && enc instanceof Transform);
  if (mode === "gcm") {
    enc.setAAD(Buffer.from("header:")).setAAD(Buffer.from("data"));
    dec.setAAD(Buffer.from("header:data"));
  }
  let result = "";
  for (const part of [data.subarray(0,4),data.subarray(4,16),data.subarray(16)])
    result += enc.update(part,undefined,"base64");
  assert.equal(result+enc.final("base64"),expected);
  const bytes = Buffer.from(expected,"base64");
  let plain = dec.update(bytes.subarray(0,8),undefined,"utf8");
  plain += dec.update(bytes.subarray(8),undefined,"utf8");
  if (mode === "gcm") {
    const tag = enc.getAuthTag();
    assert.equal(tag.toString("hex"),"15e62e90f863b057609372c9");
    dec.setAuthTag(tag);
    tag.fill(0);
    assert.throws(() => dec.setAuthTag(tag),{code:"ERR_CRYPTO_INVALID_STATE"});
    assert.throws(() => dec.setAAD(tag),{code:"ERR_CRYPTO_INVALID_STATE"});
    const wrong = createDecipheriv(name,key,nonce,opts);
    wrong.setAAD(Buffer.from("wrong")).setAuthTag(enc.getAuthTag());
    wrong.update(bytes);
    assert.throws(() => wrong.final(),/unable to authenticate/);
    assert.throws(() => wrong.final(),{code:"ERR_CRYPTO_INVALID_STATE"});
    const missing = createDecipheriv(name,key,nonce);
    assert.throws(() => missing.setAuthTag(tag),{code:"ERR_CRYPTO_INVALID_AUTH_TAG"});
    assert.throws(() => missing.final(),/unable to authenticate/);
  }
  assert.equal(plain+dec.final("utf8"),text);
}
const bare = createCipheriv("aes128",key,iv).setAutoPadding(false);
assert.equal(bare.update(data).length,16);
assert.throws(() => bare.final(),{code:"ERR_OSSL_WRONG_FINAL_BLOCK_LENGTH",reason:"wrong final block length"});
console.log("aes ok");
"#,
    )
    .unwrap();
    check_node_entry(&entry, "aes ok\n");
}

// @ref LLP 0019.003#47-node-and-web-streams — propagate failed authentication at flush.
#[test]
fn aes_transform_rejects_bad_tag_at_end() {
    let dir = TempDir::new("node_cipher_stream");
    let entry = dir.path().join("stream.mjs");
    std::fs::write(
        &entry,
        r#"
import assert from "node:assert/strict";
import {createCipheriv,createDecipheriv} from "node:crypto";
import {Readable,Writable} from "node:stream";
import {pipeline} from "node:stream/promises";
const name = "aes-256-gcm", key = Buffer.alloc(32,13), iv = Buffer.alloc(12,27);
const a = createCipheriv(name,key,iv), b = createDecipheriv(name,key,iv);
a.on("end",()=>b.setAuthTag(a.getAuthTag()));
const output = [];
const sink = () => new Writable({write(chunk,enc,cb){output.push(chunk);cb();}});
await pipeline(Readable.from(["first","second"]),a,b,sink());
assert.equal(Buffer.concat(output).toString(),"firstsecond");
const bad = createDecipheriv(name,key,iv).setAuthTag(Buffer.alloc(16,99));
await assert.rejects(pipeline(Readable.from(["invalid"]),bad,sink()),/unable to authenticate/);
console.log("pipeline ok");
"#,
    )
    .unwrap();
    check_node_entry(&entry, "pipeline ok\n");
}

#[test]
fn snapshot_checks_native_crypto_state_and_pending_jobs() {
    let dir = TempDir::new("snapshot-crypto");
    let entry = dir.path().join("snapshot.mjs");
    for (start, reason) in [
        (
            "const h = c.createHash('sha256').update('abc');",
            "active digest",
        ),
        (
            "const enc = c.createCipheriv('aes-256-ctr',Buffer.alloc(32),Buffer.alloc(16));",
            "active digest or cipher",
        ),
        ("c.pbkdf2('abc','xyz',1,32,'sha256',()=>{});", "crypto jobs"),
        ("c.scrypt('abc','xyz',32,{N:16},()=>{});", "crypto jobs"),
        // Neither authentication failure nor early destroy may strand a handle.
        (
            r#"const key = Buffer.alloc(16), iv = Buffer.alloc(12);
               const d = c.createDecipheriv('aes-128-gcm',key,iv);
               d.update('data');
               try { d.final(); } catch {}
               c.createCipheriv('aes-128-gcm',key,iv).destroy();"#,
            "",
        ),
    ] {
        std::fs::write(
            &entry,
            format!("import c from 'node:crypto'; {start}\nexport function main() {{}}"),
        )
        .unwrap();
        let out = crate::compat::trusted(std::process::Command::new(ibex_bin()))
            .args([
                "build",
                "--snapshot",
                "--bundler",
                "native",
                "--stub",
                env!("CARGO_BIN_EXE_ibex-stub"),
            ])
            .arg(&entry)
            .arg("-o")
            .arg(dir.path().join("snapshot"))
            .output()
            .unwrap();
        if reason.is_empty() {
            assert!(out.status.success(), "{out:?}");
        } else {
            assert!(!out.status.success(), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(reason),
                "{out:?}"
            );
        }
    }
}

// @ref LLP 0019.003#32-binary-data — exercise source and packaged programs under moving GC.
#[test]
fn random_data_and_generated_keys() {
    let dir = TempDir::new("random_data_and_generated_keys");
    let entry = dir.path().join("generated.mjs");
    std::fs::write(
        &entry,
        r#"import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import { promisify } from "node:util";
import { randomInt, randomBytes, randomFill, randomUUID, randomUUIDv7, timingSafeEqual,
         generateKey, generateKeySync, createHmac, createCipheriv, createDecipheriv } from "node:crypto";
const min = Number.MIN_SAFE_INTEGER;
assert.equal(randomInt(min, min + 1), min);
assert.equal(randomInt(1), 0);
assert.throws(() => randomInt(2 ** 48), {code:"ERR_OUT_OF_RANGE"});
assert.throws(() => randomInt(0.25), {code:"ERR_INVALID_ARG_TYPE"});
assert.throws(() => randomUUID({disableEntropyCache:"true"}), {code:"ERR_INVALID_ARG_TYPE"});
assert.match(randomUUIDv7({disableEntropyCache:true}), /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
let inline = false;
randomBytes(0, (err, bytes) => { assert.ifError(err); inline = bytes.length === 0; });
assert.equal(inline, true);
const store = new AsyncLocalStorage();
await new Promise((resolve, reject) => store.run("batch", () => {
  let sync = true;
  randomInt(-4, -3, (err, n) => {
    if (err) return reject(err);
    assert.equal(sync, false);
    assert.equal(store.getStore(), "batch");
    assert.equal(n, -4);
    resolve();
  });
  sync = false;
}));
assert.equal(await promisify(randomInt)(1), 0);
const buf = Buffer.alloc(1024 * 1024 + 96, 77);
const view = new DataView(buf.buffer, buf.byteOffset + 4, buf.length - 8);
assert.equal(await promisify(randomFill)(view, 4, view.byteLength - 8), view);
assert.ok(timingSafeEqual(buf.subarray(0,8), new DataView(view.buffer, view.byteOffset + view.byteLength - 4, 8)));
assert.ok(buf.subarray(-8).equals(Buffer.alloc(8, 77)));
assert.ok(!buf.subarray(-72,-8).equals(Buffer.alloc(64, 77)));
assert.throws(() => timingSafeEqual(buf, view), {code:"ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH"});
assert.throws(() => timingSafeEqual("", buf), {code:"ERR_INVALID_ARG_TYPE"});
// Compare complete words and the short tail at different nonzero offsets.
for (let n=0;n<18;n++) {
  const a=Buffer.alloc(n+4,9).subarray(1,n+1), b=Buffer.alloc(n+6,9).subarray(3,n+3);
  assert(timingSafeEqual(a,b));
  for (let i=0;i<n;i++) { b[i]^=1; assert(!timingSafeEqual(a,b)); b[i]^=1; }
}
const mac = generateKeySync("hmac", {length:123});
assert.equal(mac.symmetricKeySize, 15);
const h = key => createHmac("sha256", key).update("sample").digest("hex");
const expected = h(mac.export());
mac.export().fill(0);
assert.equal(h(mac), expected);
assert.throws(() => generateKeySync("aes", {length:123}), {code:"ERR_INVALID_ARG_VALUE"});
const aes = await promisify(generateKey)("aes", {length:256});
assert.equal(aes.symmetricKeySize, 32);
const iv = await promisify(randomBytes)(16);
const enc = createCipheriv("aes-256-cbc", aes, iv);
const encrypted = Buffer.concat([enc.update("fixture"), enc.final()]);
const dec = createDecipheriv("aes-256-cbc", aes, iv);
assert.equal(Buffer.concat([dec.update(encrypted),dec.final()]).toString(), "fixture");
console.log("generated");"#,
    )
    .unwrap();
    check_node_entry(&entry, "generated\n");
}

// @ref LLP 0019.003#32-binary-data — exercise source and packaged programs under moving GC.
#[test]
fn web_random_values_and_quota_errors() {
    let dir = TempDir::new("web_random_values_and_quota_errors");
    let entry = dir.path().join("quota.mjs");
    std::fs::write(
        &entry,
        r#"import assert from "node:assert/strict";
import {getRandomValues} from "node:crypto";
const unbound = globalThis.crypto.getRandomValues;
assert.throws(() => unbound(new Uint8Array(1)), {code:"ERR_INVALID_THIS"});
assert.throws(() => globalThis.crypto.getRandomValues(), {code:"ERR_MISSING_ARGS"});
for (const Kind of [BigInt64Array, BigUint64Array]) {
  const bytes = new Uint8Array(65552).fill(42);
  const view = new Kind(bytes.buffer, 8, 8192);
  assert.equal(getRandomValues(view), view);
  assert.equal(bytes[7], 42);
  assert.equal(bytes[65544], 42);
  assert.ok(bytes.subarray(8,72).some(n => n !== 42));
}
assert.throws(() => getRandomValues(new BigUint64Array(8193)), err => {
  assert.ok(err instanceof QuotaExceededError && err instanceof DOMException);
  assert.equal(err.code, 22);
  assert.equal(err.quota, null);
  assert.equal(structuredClone(err).requested, null);
  return true;
});
assert.throws(() => getRandomValues(new Float64Array(1)), {name:"TypeMismatchError"});
assert.throws(() => new QuotaExceededError("bad", {quota:2, requested:1}), RangeError);
const original = new QuotaExceededError("space", {quota:"10", requested:12});
const plain = new DOMException("space", "QuotaExceededError");
const [err, again, other] = structuredClone([original, original, plain]);
assert.equal(err, again);
assert.ok(err instanceof QuotaExceededError && Error.isError(err));
assert.equal(Error.isError(Object.create(Error.prototype)), false);
assert.equal(err.stack, original.stack);
assert.equal(err.quota, 10);
assert.equal(err.requested, 12);
assert.ok(!(other instanceof QuotaExceededError));
console.log("quota");"#,
    )
    .unwrap();
    check_node_entry(&entry, "quota\n");
}

// @ref LLP 0019.003#32-binary-data — exercise source and packaged programs under moving GC.
#[test]
fn rsa_keys_signatures_and_encryption() {
    let dir = TempDir::new("rsa_keys_signatures_and_encryption");
    let entry = dir.path().join("rsa.mjs");
    std::fs::write(
        &entry,
        r#"import assert from "node:assert/strict";
import {constants, generateKeyPair, createPrivateKey, createPublicKey, sign, verify,
        createSign, createVerify, publicEncrypt, privateDecrypt} from "node:crypto";
import {promisify} from "node:util";
import {RSA_PKCS1_PSS_PADDING} from "node:constants";
assert.equal(RSA_PKCS1_PSS_PADDING, constants.RSA_PKCS1_PSS_PADDING);
const pss = {padding:constants.RSA_PKCS1_PSS_PADDING,saltLength:constants.RSA_PSS_SALTLEN_DIGEST};
const data = Buffer.from("Ibex test fixture");
// SPKI and PSS signature from Node v26.7.0. Only the public half is needed.
const spki = Buffer.from("MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA5cCftbzi2TvY6ssZiIkQM1u4KGShGyZnA3Zv1PoZid8fGr9vhHKB0drxyWwG0H5kn19EYNndkAiQOyYRSsIpRDMwSWcCMwSlCh28cnENOU6PmgtHqEyRfAQDCfCL9Ad8iy6LU/S+LZTqWsUr1qgs+tI8ViWi5cPZ8b/iN8rPI0sEcs0KAbLZRwjn5nd1PpoF/+QLSRvq4gthxm3w+eBkS4XCtu+kBQiKuQNCkIUikW7XmByOR1+yMIZ7TLYVlSG5CFN5LEqIBa7Bt9QK86lVfo9QMzSgRTKp3YEvdfuSy45idlbUg0ObWff+9mpUqtfg/6Uk05X99eWZ5+yYjcVZfQIDAQAB","base64");
const signature = Buffer.from("qsWN/YUL62Lqq5vglYRZ8Um7oBb+Px7ciFSxSnMOKPgvoBURsHxFSs/BCP6Xk8P+udVtlIX8AGidZOq7+197lgvYE6TcEOeWdVLxk4z8Hlcc2L5iUyHcJdWDv8TrNDqIhCI3xw8xqX6Z3lQ/ASnfAaX8liMkiu+igm6eCwP5vWebg8FMy61rhnECC7h5BQixqCeyvKenA/gy2CzK5ZXGNJSHgCJ3CHf4lN1idTYHRdzV5tQZ8wPBDI4P7yhR9YeNUlqFqr01fHJHtZdWkorESwZneM0qELeaqw/rVizpOl1rttbfJf7RJ8ARgTLDrBpln/R+3OLgg8JgyCBlVYIt2A==","base64");
assert.ok(verify("sha256",data,{...pss,key:spki,type:"spki",format:"der"},signature));
assert.ok(!verify("sha256",data,{...pss,key:spki,type:"spki",format:"der",saltLength:0},signature));
const pair = await promisify(generateKeyPair)("rsa",{modulusLength:2048});
const {publicKey,privateKey} = pair;
assert.equal(privateKey.asymmetricKeyType,"rsa");
assert.deepEqual(publicKey.asymmetricKeyDetails,{modulusLength:2048,publicExponent:65537n});
const pub = createPublicKey(privateKey);
const jwk = pub.export({format:"jwk"});
assert.deepEqual(Object.keys(jwk).sort(),["e","kty","n"]);
assert.ok(createPublicKey({key:jwk,format:"jwk"}).equals(publicKey));
const secret = privateKey.export({format:"jwk"});
assert.ok(createPrivateKey({key:secret,format:"jwk"}).equals(privateKey));
assert.throws(()=>createPrivateKey({key:jwk,format:"jwk"}),{code:"ERR_CRYPTO_INVALID_JWK"});
for (const type of ["pkcs1","pkcs8"]) {
  const pem = privateKey.export({format:"pem",type});
  assert.ok(createPrivateKey(pem).equals(privateKey));
  const der = privateKey.export({format:"der",type});
  assert.ok(createPrivateKey({key:der,format:"der",type}).equals(privateKey));
}
const publicPem = publicKey.export({format:"pem",type:"pkcs1"});
const signer = createSign("RSA-SHA384");
signer.write(data.subarray(0,4));
signer.end(data.subarray(4));
const sig = signer.sign(privateKey);
const verifier = createVerify("SHA384");
verifier.update(data);
assert.ok(verifier.verify(publicPem,sig));
assert.ok(sig.equals(sign("sha384",data,privateKey)));
const asyncSig = await promisify(sign)("sha512",data,{...pss,key:privateKey});
assert.ok(await promisify(verify)("sha512",data,{...pss,key:publicKey},asyncSig));
assert.ok(!verify("sha512",data.subarray(1),{...pss,key:publicKey},asyncSig));
const label = new DataView(data.buffer,data.byteOffset+2,5);
const opts = {oaepHash:"sha256",oaepLabel:label};
const encrypted = publicEncrypt({key:publicKey,...opts},data);
assert.throws(()=>privateDecrypt({key:privateKey,oaepHash:"sha256"},encrypted),{code:"ERR_OSSL_RSA_OAEP_DECODING_ERROR"});
assert.ok(privateDecrypt({key:privateKey,...opts},encrypted).equals(data));
assert.ok(privateDecrypt(privateKey,publicEncrypt(publicPem,data)).equals(data));
console.log("rsa");"#,
    )
    .unwrap();
    check_node_entry(&entry, "rsa\n");
}

// @ref LLP 0019.003#32-binary-data — exercise source and packaged programs under moving GC.
#[test]
fn key_agreement_and_web_crypto_brand() {
    let dir = TempDir::new("key_agreement_and_web_crypto_brand");
    let entry = dir.path().join("agreement.mjs");
    std::fs::write(
        &entry,
        r#"import assert from "node:assert/strict";
import {diffieHellman, generateKeyPairSync, webcrypto} from "node:crypto";
import {isCryptoKey,isKeyObject} from "node:util/types";
import {AsyncLocalStorage} from "node:async_hooks";
const store = new AsyncLocalStorage();
const web = await webcrypto.subtle.importKey("raw",new Uint8Array(16),"AES-GCM",false,["encrypt"]);
assert.equal(isCryptoKey(web),true);
assert.equal(isKeyObject(web),false);
assert.equal(isCryptoKey(Object.create(CryptoKey.prototype)),false);
let previous;
for (const [namedCurve,len] of [["prime256v1",32],["secp384r1",48]]) {
  const alice = generateKeyPairSync("ec",{namedCurve}), bob = generateKeyPairSync("ec",{namedCurve});
  assert.equal(isCryptoKey(alice.privateKey),false);
  const expected = diffieHellman({privateKey:alice.privateKey,publicKey:bob.publicKey});
  assert.equal(expected.length,len);
  const actual = await store.run(len,()=>new Promise((resolve,reject)=>{
    let sync = true;
    diffieHellman({privateKey:bob.privateKey,publicKey:alice.publicKey},(err,bytes)=>{
      assert.equal(sync,false);
      assert.equal(store.getStore(),len);
      if (err) reject(err);
      else resolve(bytes);
    });
    sync = false;
  }));
  assert.ok(actual.equals(expected));
  assert.throws(()=>diffieHellman({privateKey:bob.publicKey,publicKey:alice.publicKey}),
    {code:"ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE"});
  if (previous) assert.throws(()=>diffieHellman({privateKey:previous,publicKey:alice.publicKey}),
    {code:"ERR_OSSL_MISMATCHING_DOMAIN_PARAMETERS"});
  previous = bob.privateKey;
}
console.log("agreement");"#,
    )
    .unwrap();
    check_node_entry(&entry, "agreement\n");
}
