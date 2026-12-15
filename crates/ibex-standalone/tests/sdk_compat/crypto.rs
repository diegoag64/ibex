use super::{TempDir, check_node_entry, ibex_bin};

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
const {AsyncLocalStorage} = require("node:async_hooks");
const {pbkdf2, pbkdf2Sync, hkdf, hkdfSync, createSecretKey} = require("node:crypto");
const context = new AsyncLocalStorage();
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
let sync = true;
let calls = 0;
function check(err, value, format, expected) {
  assert(!sync);
  assert.equal(err,null);
  assert.equal(context.getStore(),format);
  assert(format === "hkdf" ? value instanceof ArrayBuffer : Buffer.isBuffer(value));
  assert.equal(Buffer.from(value).toString("hex"),expected);
  if (++calls === 2) console.log("derived");
  assert(calls <= 2);
}
context.run("pbkdf2",()=>pbkdf2(view,salt,3,12,"sha256",(err,v)=>check(err,v,"pbkdf2",pass)));
context.run("hkdf",()=>hkdf("sha256",key,salt,view,16,(err,v)=>check(err,v,"hkdf",derived)));
view.fill(0);
salt.fill(0);
sync = false;"#,
    )
    .unwrap();
    check_node_entry(&entry, "derived\n");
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
        let out = std::process::Command::new(ibex_bin())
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
