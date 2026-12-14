// Feature-gated Tier 1/opt-in modules: `node:zlib` (over flate2) and `node:crypto` (pure Rust).
// Compiled into stub ONLY when `zlib` or `crypto` feature is enabled (`LLP 0019`).

export function init(host, handle) {
  const { Buffer, modules } = handle._ctx;
  const { Transform } = modules["node:stream"];

  // @ref LLP 0019.003#32-binary-data — byte consumers use the view's
  // exact byte range even when Buffer.from would convert each element.
  function toBuf(input, encoding) {
    if (ArrayBuffer.isView(input))
      return Buffer.from(new Uint8Array(input.buffer,input.byteOffset,input.byteLength));
    return typeof input === "string" ? Buffer.from(input,encoding) : Buffer.from(input);
  }

  // --- node:zlib (when Rust zlib ops are linked) ---
  if (typeof host.zlibOp === "function") {
    function runZlib(kind, input) {
      const raw = host.zlibOp(kind, toBuf(input));
      return new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
    }
    function cbWrap(syncFn) {
      return (input, optsOrCb, maybeCb) => {
        const cb = typeof optsOrCb === "function" ? optsOrCb : maybeCb;
        Promise.resolve().then(() => {
          try { cb(null, syncFn(input)); } catch (e) { cb(e); }
        });
      };
    }
    const gzipSync = (buf) => runZlib(0, buf);
    const gunzipSync = (buf) => runZlib(1, buf);
    const deflateSync = (buf) => runZlib(2, buf);
    const inflateSync = (buf) => runZlib(3, buf);
    const deflateRawSync = (buf) => runZlib(4, buf);
    const inflateRawSync = (buf) => runZlib(5, buf);
    const unzipSync = (buf) => runZlib(6, buf);
    function makeZlibStream(kind) {
      const chunks = [];
      const tr = new Transform();
      tr.write = function (chunk, enc, cb) {
        chunks.push(typeof chunk === "string" ? Buffer.from(chunk, typeof enc === "string" ? enc : "utf8") : Buffer.from(chunk));
        const fn = typeof enc === "function" ? enc : cb;
        if (typeof fn === "function") fn();
        return true;
      };
      tr.end = function (chunk, enc, cb) {
        if (chunk !== undefined && typeof chunk !== "function") tr.write(chunk, enc);
        try {
          const out = runZlib(kind, Buffer.concat(chunks));
          if (out.length > 0) tr.emit("data", out);
          tr._ended = true;
          tr.emit("end");
          tr.emit("finish");
          tr.emit("close");
        } catch (e) {
          tr.emit("error", e);
        }
        const fn = typeof chunk === "function" ? chunk : typeof enc === "function" ? enc : cb;
        if (typeof fn === "function") fn();
        return tr;
      };
      return tr;
    }

    // @ref LLP 0019.003#52-http-client — clients read compression flags before choosing a codec.
    const constants = Object.freeze({
      Z_NO_FLUSH:0, Z_PARTIAL_FLUSH:1, Z_SYNC_FLUSH:2, Z_FULL_FLUSH:3, Z_FINISH:4, Z_BLOCK:5,
      Z_OK:0, Z_STREAM_END:1, Z_NEED_DICT:2, Z_ERRNO:-1, Z_STREAM_ERROR:-2, Z_DATA_ERROR:-3,
      Z_MEM_ERROR:-4, Z_BUF_ERROR:-5, Z_VERSION_ERROR:-6,
      Z_NO_COMPRESSION:0, Z_BEST_SPEED:1, Z_BEST_COMPRESSION:9, Z_DEFAULT_COMPRESSION:-1,
      Z_FILTERED:1, Z_HUFFMAN_ONLY:2, Z_RLE:3, Z_FIXED:4, Z_DEFAULT_STRATEGY:0,
      Z_MIN_WINDOWBITS:8, Z_MAX_WINDOWBITS:15, Z_DEFAULT_WINDOWBITS:15,
      Z_MIN_CHUNK:64, Z_MAX_CHUNK:Infinity, Z_DEFAULT_CHUNK:16384,
      Z_MIN_MEMLEVEL:1, Z_MAX_MEMLEVEL:9, Z_DEFAULT_MEMLEVEL:8,
      Z_MIN_LEVEL:-1, Z_MAX_LEVEL:9, Z_DEFAULT_LEVEL:-1,
      BROTLI_OPERATION_PROCESS:0, BROTLI_OPERATION_FLUSH:1, BROTLI_OPERATION_FINISH:2,
      BROTLI_OPERATION_EMIT_METADATA:3, ZSTD_e_continue:0, ZSTD_e_flush:1, ZSTD_e_end:2,
    });
    const zlibMod = {
      constants, unzipSync, unzip: cbWrap(unzipSync), createUnzip: () => makeZlibStream(6),
      gzipSync, gunzipSync, deflateSync, inflateSync, deflateRawSync, inflateRawSync,
      gzip: cbWrap(gzipSync),
      gunzip: cbWrap(gunzipSync),
      deflate: cbWrap(deflateSync),
      inflate: cbWrap(inflateSync),
      deflateRaw: cbWrap(deflateRawSync),
      inflateRaw: cbWrap(inflateRawSync),
      createGzip: () => makeZlibStream(0),
      createGunzip: () => makeZlibStream(1),
      createDeflate: () => makeZlibStream(2),
      createInflate: () => makeZlibStream(3),
      createDeflateRaw: () => makeZlibStream(4),
      createInflateRaw: () => makeZlibStream(5),
    };
    modules["node:zlib"] = zlibMod;
  }

  // --- node:crypto (when Rust crypto ops are linked) ---
  if (typeof host.cryptoRandomBytes === "function") {
    function randomBytes(size, cb) {
      const n = size | 0;
      if (n < 0) throw new RangeError("size must be >= 0");
      const raw = host.cryptoRandomBytes(n);
      const buf = new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
      if (typeof cb === "function") { Promise.resolve().then(() => cb(null, buf)); return undefined; }
      return buf;
    }

    // @ref LLP 0019.003#32-binary-data — size and offset count elements of the caller's view.
    function fillView(buf, offset = 0, size) {
      const view = ArrayBuffer.isView(buf);
      if (!view && !(buf instanceof ArrayBuffer) &&
          !(typeof SharedArrayBuffer === "function" && buf instanceof SharedArrayBuffer))
        throw Object.assign(new TypeError("Expected a buffer or view"), {code:"ERR_INVALID_ARG_TYPE"});
      const unit = buf.BYTES_PER_ELEMENT || 1;
      function bytes(name, n, max) {
        if (typeof n !== "number") throw Object.assign(new TypeError(name + " must be a number"), {code:"ERR_INVALID_ARG_TYPE"});
        if (!(n >= 0 && n * unit <= max)) throw Object.assign(new RangeError(name + " out of range"), {code:"ERR_OUT_OF_RANGE"});
        return Math.trunc(n * unit);
      }
      const start = bytes("offset", offset, buf.byteLength);
      const left = buf.byteLength - start;
      const count = size === undefined ? left : bytes("size", size, left);
      return new Uint8Array(view ? buf.buffer : buf, (view ? buf.byteOffset : 0) + start, count);
    }
    function fillBytes(view) {
      const limit = 65536;
      for (let i = 0; i < view.length; i += limit)
        view.set(host.cryptoRandomBytes(Math.min(limit, view.length - i)), i);
    }
    function randomFillSync(buf, offset, size) {
      fillBytes(fillView(buf, offset, size));
      return buf;
    }
    function randomFill(buf, offset, size, cb) {
      if (typeof offset === "function") { cb = offset; offset = size = undefined; }
      else if (typeof size === "function") { cb = size; size = undefined; }
      if (typeof cb !== "function") throw Object.assign(new TypeError("Expected a callback"), {code:"ERR_INVALID_ARG_TYPE"});
      const view = fillView(buf, offset, size);
      handle._ctx.proc.nextTick(() => {
        try { fillBytes(view); } catch (err) { cb(err); return; }
        cb(null, buf);
      });
    }

    function randomUUID() { return host.cryptoRandomUUID(); }

    function randomInt(min, max) {
      let lo = 0, hi = min;
      if (max !== undefined) { lo = min; hi = max; }
      if (!Number.isSafeInteger(lo) || !Number.isSafeInteger(hi) || hi <= lo) {
        throw new RangeError("randomInt: invalid range");
      }
      const span = hi - lo;
      const b = randomBytes(6);
      const val = b[0] * 0x10000000000 + b[1] * 0x100000000 + b[2] * 0x1000000 + b[3] * 0x10000 + b[4] * 0x100 + b[5];
      return lo + (val % span);
    }

    function timingSafeEqual(a, b) {
      const ba = toBuf(a);
      const bb = toBuf(b);
      if (ba.length !== bb.length) throw new RangeError("Input buffers must have the same byte length");
      return host.cryptoTimingSafeEqual(ba, bb);
    }

    class Hash {
      constructor(alg) { this._alg = String(alg).toLowerCase(); this._chunks = []; this._done = false; }
      update(data, enc) {
        if (this._done) throw new Error("Digest already called");
        this._chunks.push(toBuf(data,enc));
        return this;
      }
      digest(enc) {
        if (this._done) throw new Error("Digest already called");
        this._done = true;
        const raw = host.cryptoHash(this._alg, Buffer.concat(this._chunks));
        const buf = new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
        return enc ? buf.toString(enc) : buf;
      }
    }

    class Hmac {
      constructor(alg, key) {
        this._alg = String(alg).toLowerCase();
        this._key = toBuf(key);
        this._chunks = [];
        this._done = false;
      }
      update(data, enc) {
        if (this._done) throw new Error("Digest already called");
        this._chunks.push(toBuf(data,enc));
        return this;
      }
      digest(enc) {
        if (this._done) throw new Error("Digest already called");
        this._done = true;
        const raw = host.cryptoHmac(this._alg, this._key, Buffer.concat(this._chunks));
        const buf = new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
        return enc ? buf.toString(enc) : buf;
      }
    }

    function createHash(alg) { return new Hash(alg); }
    function hash(algorithm, data, options = "hex") {
      const invalid = msg => Object.assign(new TypeError(msg), {code:"ERR_INVALID_ARG_TYPE"});
      if (typeof algorithm !== "string") throw invalid("Expected a hash algorithm");
      if (typeof data !== "string" && !ArrayBuffer.isView(data)) throw invalid("Expected a string or view");
      if (!options || (typeof options !== "string" && typeof options !== "object")) throw invalid("Expected encoding or options");
      const enc = typeof options === "string" ? options : options.outputEncoding ?? "hex";
      if (enc !== "buffer" && !Buffer.isEncoding(enc)) {
        throw Object.assign(new TypeError("Invalid output encoding"), {code:"ERR_INVALID_ARG_VALUE"});
      }
      const raw = host.cryptoHash(algorithm.toLowerCase(), typeof data === "string"
        ? Buffer.from(data) : new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
      if (options.outputLength !== undefined && options.outputLength !== raw.byteLength) {
        throw new Error("Invalid digest length");
      }
      const result = new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
      return enc === "buffer" ? result : result.toString(enc);
    }
    function createHmac(alg, key) { return new Hmac(alg, key); }

    function pbkdf2Sync(password, salt, iterations, keylen, digest) {
      const raw = host.cryptoPbkdf2(toBuf(password), toBuf(salt), Number(iterations), Number(keylen), String(digest).toLowerCase());
      return new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
    }
    function pbkdf2(password, salt, iterations, keylen, digest, cb) {
      Promise.resolve().then(() => {
        try { cb(null, pbkdf2Sync(password, salt, iterations, keylen, digest)); } catch (e) { cb(e); }
      });
    }

    function hkdfSync(digest, ikm, salt, info, keylen) {
      const raw = host.cryptoHkdf(String(digest).toLowerCase(), toBuf(ikm), toBuf(salt), toBuf(info), Number(keylen));
      return raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength);
    }

    const cryptoMod = {
      randomBytes, randomFill, randomFillSync, randomUUID, randomInt, timingSafeEqual,
      hash, createHash, createHmac, pbkdf2Sync, pbkdf2, hkdfSync,
      getRandomValues: view => cryptoMod.webcrypto.getRandomValues(view),
      webcrypto: globalThis.crypto,
      getHashes: () => ["sha1", "sha256", "sha384", "sha512"],
    };
    modules["node:crypto"] = cryptoMod;
  }
}
