// Feature-gated node:crypto operations.
export function init(host, handle) {
  const { Buffer, modules } = handle._ctx;

  // @ref LLP 0019.003#32-binary-data — byte consumers use the view's
  // exact byte range even when Buffer.from would convert each element.
  function toBuf(input, encoding) {
    if (ArrayBuffer.isView(input))
      return Buffer.from(new Uint8Array(input.buffer,input.byteOffset,input.byteLength));
    return typeof input === "string" ? Buffer.from(input,encoding) : Buffer.from(input);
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
