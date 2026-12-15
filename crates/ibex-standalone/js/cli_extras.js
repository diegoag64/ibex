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
      const buf = Buffer.from(raw.buffer, raw.byteOffset, raw.byteLength);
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

    const { Transform } = modules["node:stream"];
    const invalid = (name, type, value) => handle._ctx.argumentTypeError(name, type, value);
    const valueError = message => Object.assign(new TypeError(message), {code:"ERR_INVALID_ARG_VALUE"});
    const warnings = new Set();
    function warn(code, msg) {
      if (warnings.has(code)) return;
      warnings.add(code);
      handle._ctx.proc.emitWarning(msg, "DeprecationWarning", code);
    }

    // @ref LLP 0019.003#32-binary-data — a secret key owns a snapshot.
    // Keep the backing bytes out of properties and copy on every export.
    const secrets = new WeakMap();
    handle._ctx.isKeyObject = key => secrets.has(key);
    class KeyObject {
      constructor() {
        throw valueError("The argument 'type' is invalid");
      }
      get type() { return "secret"; }
      get [Symbol.toStringTag]() { return "KeyObject"; }
      equals(other) {
        if (!secrets.has(other)) throw invalid("otherKeyObject", "KeyObject", other);
        const a = secrets.get(this), b = secrets.get(other);
        return a.length === b.length && host.cryptoTimingSafeEqual(a, b);
      }
    }
    class SecretKeyObject extends KeyObject {
      get symmetricKeySize() { return secrets.get(this).byteLength; }
      export(options = {}) {
        if (!options || typeof options !== "object" || Array.isArray(options))
          throw invalid("options", "object", options);
        const bytes = secrets.get(this);
        if (options.format === "jwk") return {kty:"oct", k:bytes.toString("base64url")};
        if (options.format !== undefined && options.format !== "buffer")
          throw valueError("Invalid secret key format");
        return Buffer.from(bytes);
      }
    }
    function keyBytes(key, encoding, name = "key") {
      if (typeof key === "string" || ArrayBuffer.isView(key)) return toBuf(key, encoding);
      if (key instanceof ArrayBuffer || (typeof SharedArrayBuffer === "function" && key instanceof SharedArrayBuffer))
        return Buffer.from(new Uint8Array(key));
      throw invalid(name, "string or a buffer source", key);
    }
    function createSecretKey(key, encoding) {
      const obj = Object.create(SecretKeyObject.prototype);
      secrets.set(obj, keyBytes(key, encoding));
      return obj;
    }

    const sizes = {
      md5:16, sha1:20, sha224:28, sha256:32, sha384:48, sha512:64,
      "sha512-224":28, "sha512-256":32,
      "sha3-224":28, "sha3-256":32, "sha3-384":48, "sha3-512":64,
      shake128:16, shake256:32,
    };
    const aliases = {
      dss1:"sha1", "sha-1":"sha1", "sha-224":"sha224", "sha-256":"sha256",
      "sha-384":"sha384", "sha-512":"sha512", "sha-512/224":"sha512-224",
      "sha-512/256":"sha512-256", "shake-128":"shake128", "shake-256":"shake256",
    };
    function canonical(name) {
      const lower = name.toLowerCase();
      return Object.hasOwn(aliases,lower) ? aliases[lower] : lower;
    }
    function algorithm(name, kind) {
      if (typeof name !== "string") throw invalid(kind === "hmac" ? "hmac" : "algorithm", "string", name);
      const alg = canonical(name);
      if (kind === "hmac" && (!Object.hasOwn(sizes,alg) || alg.startsWith("shake")))
        throw Object.assign(new Error("Invalid digest: " + name), {code:"ERR_CRYPTO_INVALID_DIGEST"});
      if (!Object.hasOwn(sizes,alg))
        throw new Error(kind === "once" ? "Digest method " + name + " is not supported" : "Digest method not supported");
      return alg;
    }
    function digestLength(alg, options, once) {
      const len = options?.outputLength;
      const xof = alg.startsWith("shake");
      if (len === undefined) {
        if (xof) warn("DEP0198","Creating SHAKE128/256 digests without an explicit options.outputLength is deprecated.");
        return sizes[alg];
      }
      if (typeof len !== "number") throw invalid("options.outputLength", "number", len);
      if (!Number.isInteger(len) || len < 0 || len > 0xffffffff || (xof && len > 64 * 1024 * 1024))
        throw Object.assign(new RangeError("Invalid outputLength"), {code:"ERR_OUT_OF_RANGE"});
      if (!xof && sizes[alg] !== len) {
        if (once) throw new Error("Output length " + len + " is invalid for " + alg + ", which does not support XOF");
        throw Object.assign(new Error("Invalid digest length"), {code:"ERR_OSSL_EVP_NOT_XOF_OR_INVALID_LENGTH"});
      }
      return len;
    }
    function inputBytes(data, enc) {
      if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer,data.byteOffset,data.byteLength);
      if (typeof data !== "string") throw invalid("data", "string or an instance of Buffer, TypedArray, or DataView", data);
      if (typeof enc === "string" && enc.toLowerCase() === "hex" && data.length % 2)
        throw valueError("The argument 'encoding' is invalid for data of length " + data.length + ". Received 'hex'");
      return Buffer.from(data,Buffer.isEncoding(enc) ? enc : "utf8");
    }
    function asBuffer(raw) { return Buffer.from(raw.buffer,raw.byteOffset,raw.byteLength); }
    function hash(name, data, options = "hex") {
      const alg = algorithm(name, "once");
      if (typeof options !== "string" && (!options || typeof options !== "object" || Array.isArray(options)))
        throw invalid("options", "object", options);
      let enc = typeof options === "string" ? options : options.outputEncoding;
      if (enc === undefined) enc = "hex";
      if (typeof enc !== "string") throw invalid("outputEncoding", "string", enc);
      if (enc && enc !== "buffer" && !Buffer.isEncoding(enc))
        throw valueError("The argument 'outputEncoding' is invalid. Received '" + enc + "'");
      const result = asBuffer(host.cryptoHash(alg, inputBytes(data), digestLength(alg,options,true)));
      return enc === "buffer" ? result : result.toString(enc || "utf8");
    }

    // @ref LLP 0019.003#32-binary-data — the stream and update() advance
    // one Rust digest. Finalization releases it even if the JS object lives on.
    const states = new WeakMap();
    const cleanup = typeof FinalizationRegistry === "function" ?
      new FinalizationRegistry(id => host.cryptoHashFinish(id)) : null;
    function finalized() {
      return Object.assign(new Error("Digest already called"), {code:"ERR_CRYPTO_HASH_FINALIZED"});
    }
    function close(stream, state, len) {
      const id = state.id;
      state.id = undefined;
      cleanup?.unregister(stream);
      if (len === undefined) host.cryptoHashFinish(id);
      else return asBuffer(host.cryptoHashFinish(id,len));
    }
    class DigestStream extends Transform {
      update(data, encoding) {
        const state = states.get(this);
        if (state.done) throw finalized();
        if (state.id === undefined)
          throw Object.assign(new Error("Hash update failed"), {code:"ERR_CRYPTO_HASH_UPDATE_FAILED"});
        host.cryptoHashUpdate(state.id, inputBytes(data, encoding));
        return this;
      }
      digest(encoding) {
        const state = states.get(this);
        if (state.done && !state.hmac) throw finalized();
        const enc = encoding && String(encoding);
        const result = state.id !== undefined ? close(this,state,state.length) : state.result ?? Buffer.alloc(0);
        state.done = true;
        state.result = undefined;
        return Buffer.isEncoding(enc) ? result.toString(enc) : result;
      }
      _transform(data, encoding, done) {
        try { this.update(data,encoding); }
        catch (err) { done(err); return; }
        done();
      }
      _flush(done) {
        const state = states.get(this);
        if (state.id === undefined) return done(finalized());
        let result;
        try {
          result = close(this,state,state.length);
          // Node allows one explicit digest after a hash stream finishes.
          if (!state.hmac) state.result = Buffer.from(result);
        } catch (err) { done(err); return; }
        done(null,result);
      }
      _destroy(err, done) {
        const state = states.get(this);
        if (state?.id !== undefined) close(this,state);
        done(err);
      }
    }

    function open(proto, alg, options, key, original) {
      const hmac = key !== undefined;
      const length = hmac ? sizes[alg] : digestLength(alg, options, false);
      const stream = Object.create(proto);
      Transform.call(stream,options && typeof options === "object" ? options : {});
      const id = original ? host.cryptoHashCopy(original.id) :
        hmac ? host.cryptoHashOpen(alg,key) : host.cryptoHashOpen(alg);
      states.set(stream, {alg, id, hmac, length, done:false});
      cleanup?.register(stream,id,stream);
      return stream;
    }
    function createHash(name, options) {
      return open(Hash.prototype,algorithm(name,"hash"),options);
    }
    function createHmac(name, key, options) {
      const alg = algorithm(name,"hmac");
      return open(Hmac.prototype,alg,options,secrets.get(key) ?? keyBytes(key,options?.encoding));
    }
    function Hash(name, options) {
      warn("DEP0179","crypto.Hash constructor is deprecated.");
      return open(new.target?.prototype ?? Hash.prototype,algorithm(name,"hash"),options);
    }
    function Hmac(name, key, options) {
      warn("DEP0181","crypto.Hmac constructor is deprecated.");
      return open(new.target?.prototype ?? Hmac.prototype,algorithm(name,"hmac"),options,
        secrets.get(key) ?? keyBytes(key,options?.encoding));
    }
    for (const ctor of [Hash,Hmac]) {
      Object.setPrototypeOf(ctor.prototype,DigestStream.prototype);
      Object.setPrototypeOf(ctor,Transform);
    }
    Hash.prototype.copy = function copy(options) {
      const state = states.get(this);
      if (state.id === undefined) throw finalized();
      return open(Hash.prototype,state.alg,options,undefined,state);
    };

    // @ref LLP 0019.003#32-binary-data — reject bad arguments on the
    // calling stack, then keep only the callback and its context in JS.
    const pending = new Map();
    let sequence = 0;
    handle.onCrypto = (id, err, bytes) => {
      const {cb, convert} = pending.get(id);
      pending.delete(id);
      cb(err, err ? undefined : convert(bytes));
    };
    function submit(operation, args, cb, resource, convert) {
      if (typeof cb !== "function") throw invalid("callback","function",cb);
      const id = ++sequence;
      const bound = handle._ctx.captureCallback?.(cb,resource) || cb;
      operation(...args,id);
      pending.set(id,{cb:bound,convert});
    }
    function integer(name, n, min, max) {
      if (typeof n !== "number") throw invalid(name,"number",n);
      if (!Number.isInteger(n) || n < min || n > max) {
        const range = Number.isInteger(n) ? ">= " + min + " && <= " + max : "an integer";
        throw Object.assign(new RangeError('The value of "' + name + '" is out of range. It must be ' +
          range + ". Received " + n), {code:"ERR_OUT_OF_RANGE"});
      }
      return n;
    }
    function kdfAlgorithm(name) {
      if (typeof name !== "string") throw invalid("digest","string",name);
      const alg = canonical(name);
      if (!Object.hasOwn(sizes,alg) || alg.startsWith("shake"))
        throw Object.assign(new TypeError("Invalid digest: " + name),{code:"ERR_CRYPTO_INVALID_DIGEST"});
      return alg;
    }
    function pbkdfArgs(password, salt, iterations, length, digest) {
      const pass = keyBytes(password,undefined,"password");
      const bytes = keyBytes(salt,undefined,"salt");
      integer("iterations",iterations,1,10000000);
      integer("keylen",length,0,1048576);
      return [kdfAlgorithm(digest),pass,bytes,iterations,length];
    }
    function pbkdf2Sync(password, salt, iterations, length, digest) {
      return asBuffer(host.cryptoPbkdf2(...pbkdfArgs(password,salt,iterations,length,digest)));
    }
    function pbkdf2(password, salt, iterations, length, digest, cb) {
      if (typeof digest === "function") digest = undefined;
      const args = pbkdfArgs(password,salt,iterations,length,digest);
      submit(host.cryptoPbkdf2,args,cb,"PBKDF2REQUEST",asBuffer);
    }
    function hkdfArgs(digest, ikm, salt, info, length) {
      if (typeof digest !== "string") throw invalid("digest","string",digest);
      const key = secrets.get(ikm) ?? keyBytes(ikm,undefined,"ikm");
      const bytes = keyBytes(salt,undefined,"salt");
      const context = keyBytes(info,undefined,"info");
      integer("length",length,0,modules["node:buffer"].kMaxLength);
      integer("info",context.length,0,1024);
      const alg = kdfAlgorithm(digest);
      if (length > 255 * sizes[alg])
        throw Object.assign(new RangeError("Invalid key length"), {code:"ERR_CRYPTO_INVALID_KEYLEN"});
      return [alg,key,bytes,context,length];
    }
    function asArrayBuffer(raw) {
      return raw.buffer.slice(raw.byteOffset,raw.byteOffset + raw.byteLength);
    }
    function hkdfSync(digest, ikm, salt, info, length) {
      return asArrayBuffer(host.cryptoHkdf(...hkdfArgs(digest,ikm,salt,info,length)));
    }
    function hkdf(digest, ikm, salt, info, length, cb) {
      const args = hkdfArgs(digest,ikm,salt,info,length);
      submit(host.cryptoHkdf,args,cb,"HKDFREQUEST",asArrayBuffer);
    }

    // @ref LLP 0019.003#32-binary-data — keep DER private. The public raw
    // Buffer is cached and mutable, so it cannot back PEM or fingerprints.
    const CertificateDate = Date;
    const signatureNames = {
      "1.2.840.113549.1.1.4":"md5WithRSAEncryption",
      "1.2.840.113549.1.1.5":"sha1WithRSAEncryption",
      "1.2.840.113549.1.1.10":"rsassaPss",
      "1.2.840.113549.1.1.11":"sha256WithRSAEncryption",
      "1.2.840.113549.1.1.12":"sha384WithRSAEncryption",
      "1.2.840.113549.1.1.13":"sha512WithRSAEncryption",
      "1.2.840.113549.1.1.14":"sha224WithRSAEncryption",
      "1.2.840.10045.4.1":"ecdsa-with-SHA1",
      "1.2.840.10045.4.3.1":"ecdsa-with-SHA224",
      "1.2.840.10045.4.3.2":"ecdsa-with-SHA256",
      "1.2.840.10045.4.3.3":"ecdsa-with-SHA384",
      "1.2.840.10045.4.3.4":"ecdsa-with-SHA512",
      "1.3.101.112":"ED25519", "1.3.101.113":"ED448",
    };
    function fingerprint(data, algorithm) {
      return data[algorithm] ??= hash(algorithm,data.bytes).toUpperCase().match(/../g).join(":");
    }
    class X509Certificate {
      #data;
      constructor(buffer) {
        if (typeof buffer !== "string" && !ArrayBuffer.isView(buffer))
          throw invalid("buffer","string or an instance of Buffer, TypedArray, or DataView",buffer);
        const data = host.cryptoCertificate(inputBytes(buffer));
        if (!data) throw Object.assign(new Error("error:0480006C:PEM routines::no start line"),
          {code:"ERR_OSSL_PEM_NO_START_LINE"});
        this.#data = data;
      }
      get subject() { return this.#data.subject; }
      get issuer() { return this.#data.issuer; }
      get subjectAltName() { return this.#data.subjectAltName; }
      get serialNumber() { return this.#data.serialNumber; }
      get ca() { return this.#data.ca; }
      get infoAccess() { return this.#data.infoAccess; }
      get keyUsage() { return this.#data.keyUsage; }
      get signatureAlgorithmOid() { return this.#data.signatureAlgorithmOid; }
      get signatureAlgorithm() { return signatureNames[this.#data.signatureAlgorithmOid]; }
      get validFrom() { return this.#data.validFrom; }
      get validTo() { return this.#data.validTo; }
      get validFromDate() { return this.#data.start ??= new CertificateDate(this.#data.from); }
      get validToDate() { return this.#data.end ??= new CertificateDate(this.#data.to); }
      get fingerprint() { return fingerprint(this.#data,"sha1"); }
      get fingerprint256() { return fingerprint(this.#data,"sha256"); }
      get fingerprint512() { return fingerprint(this.#data,"sha512"); }
      get raw() { return this.#data.raw ??= Buffer.from(this.#data.bytes); }
      toString() {
        const data = this.#data;
        if (!data.pem) {
          const body = asBuffer(data.bytes).toString("base64").match(/.{1,64}/g).join("\n");
          data.pem = "-----BEGIN CERTIFICATE-----\n" + body + "\n-----END CERTIFICATE-----\n";
        }
        return data.pem;
      }
      toJSON() { return this.toString(); }
    }
    // @ref LLP 0019.003#32-binary-data — expose just the algorithms we
    // implement. NIDs and aliases are public inputs to getCipherInfo().
    let catalog;
    function cipherCatalog() {
      if (catalog) return catalog;
      const entries = new Map(), names = [];
      function add(mode,keyLength,nid,name,alias) {
        const blockSize = mode === "cbc" || mode === "ecb" ? 16 : 1;
        const ivLength = mode === "ecb" ? undefined : mode === "gcm" ? 12 : 16;
        const info = {mode,name:name.toLowerCase(),nid,keyLength,blockSize,ivLength};
        entries.set(nid,info);
        entries.set(info.name,info);
        names.push(name);
        if (alias) { entries.set(alias,info); names.push(alias); }
      }
      for (const [bits,ecb,ctr,gcm] of [[128,418,904,895],[192,422,905,898],[256,426,906,901]]) {
        const stem = "aes-" + bits + "-";
        add("ecb",bits/8,ecb,stem+"ecb");
        add("cbc",bits/8,ecb+1,stem+"cbc","aes"+bits);
        add("ctr",bits/8,ctr,stem+"ctr");
        add("gcm",bits/8,gcm,"id-aes"+bits+"-GCM",stem+"gcm");
      }
      catalog = {entries,names:names.sort()};
      return catalog;
    }
    function getCiphers() { return cipherCatalog().names.slice(); }
    function getCipherInfo(nameOrNid, options = {}) {
      if (typeof nameOrNid !== "string" && typeof nameOrNid !== "number")
        throw invalid("nameOrNid","one of type string or number",nameOrNid);
      if (!options || typeof options !== "object" || Array.isArray(options))
        throw invalid("options","object",options);
      const {keyLength, ivLength} = options;
      for (const [field,n] of [["keyLength",keyLength],["ivLength",ivLength]]) {
        if (n === undefined) continue;
        if (typeof n !== "number") throw invalid("options."+field,"number",n);
        if (!Number.isInteger(n) || n < 0 || n > 0xffffffff) {
          const expected = Number.isInteger(n) ? ">= 0 && <= 4294967295" : "an integer";
          throw cipherError("ERR_OUT_OF_RANGE",'The value of "options.'+field+
            '" is out of range. It must be '+expected+'. Received '+n,RangeError);
        }
      }
      const id = typeof nameOrNid === "string" ? nameOrNid.toLowerCase() : nameOrNid;
      const info = cipherCatalog().entries.get(id);
      if (!info || (keyLength !== undefined && keyLength !== info.keyLength)) return;
      if (ivLength !== undefined && info.mode !== "gcm" && ivLength !== (info.ivLength ?? 0)) return;
      const result = Object.assign(Object.create(null),info);
      if (ivLength !== undefined) result.ivLength = ivLength || undefined;
      return result;
    }
    function cipherError(code, message, Type = Error) {
      return Object.assign(new Type(message), {code});
    }
    function invalidState(method) {
      return cipherError("ERR_CRYPTO_INVALID_STATE","Invalid state" + (method ? " for operation "+method : ""));
    }
    function invalidTag(length) {
      return cipherError("ERR_CRYPTO_INVALID_AUTH_TAG","Invalid authentication tag length: "+length,TypeError);
    }
    function cipherLength(property, length) {
      if (!Number.isInteger(length) || length < 0 || length > 0xffffffff)
        throw valueError("The property 'options."+property+"' is invalid. Received " +
          (typeof length === "string" ? "'"+length+"'" : length));
      return length;
    }
    const cipherStates = new WeakMap();
    const releaseCipher = typeof FinalizationRegistry === "function" ?
      new FinalizationRegistry(id => host.cryptoCipherFinish(id)) : null;
    function openCipher(proto, decrypt, name, key, iv, options) {
      if (typeof name !== "string") throw invalid("cipher","string",name);
      const raw = secrets.get(key) ?? keyBytes(key,options?.encoding);
      const vector = iv === null ? Buffer.alloc(0) : keyBytes(iv,undefined,"iv");
      const info = cipherCatalog().entries.get(name.toLowerCase());
      if (!info) throw cipherError("ERR_CRYPTO_UNKNOWN_CIPHER","Unknown cipher");
      const gcm = info.mode === "gcm";
      if (gcm ? !vector.length || vector.length > 128 : vector.length !== (info.ivLength ?? 0))
        throw cipherError("ERR_CRYPTO_INVALID_IV","Invalid initialization vector",TypeError);
      if (raw.length !== info.keyLength)
        throw cipherError("ERR_CRYPTO_INVALID_KEYLEN","Invalid key length",RangeError);
      const length = cipherLength("authTagLength",options?.authTagLength ?? 16);
      if (gcm && ![4,8,12,13,14,15,16].includes(length)) throw invalidTag(length);
      const stream = Object.create(proto);
      Transform.call(stream,options && typeof options === "object" ? options : {});
      const id = host.cryptoCipherOpen(info.mode,raw,vector,decrypt,length);
      cipherStates.set(stream,{id,gcm,decrypt,length,padding:true,started:false});
      releaseCipher?.register(stream,id,stream);
      return stream;
    }
    function encoded(state, data, encoding, last) {
      if (!encoding || encoding === "buffer") return data;
      const name = handle._ctx.normEnc(encoding);
      if (state.decoder && state.decoder.encoding !== name)
        throw valueError("The argument 'outputEncoding' cannot be changed from '" +
          state.decoder.encoding + "'. Received '" + encoding + "'");
      state.decoder ??= new modules["node:string_decoder"].StringDecoder(encoding);
      return last ? state.decoder.end(data) : state.decoder.write(data);
    }

    // @ref LLP 0019.003#47-node-and-web-streams — write() and update()
    // advance the same cipher. A stream flush must propagate auth errors.
    class CipherStream extends Transform {
      update(data, inputEncoding, outputEncoding) {
        const state = cipherStates.get(this);
        if (state.id === undefined) throw new Error("Trying to add data in unsupported state");
        const bytes = inputBytes(data,inputEncoding);
        const raw = host.cryptoCipherUpdate(state.id,state.padding,bytes);
        if (bytes.length) state.started = true;
        return encoded(state,asBuffer(raw),outputEncoding,false);
      }
      final(outputEncoding) {
        const state = cipherStates.get(this);
        const id = state.id;
        if (id === undefined) throw invalidState();
        state.id = undefined;
        releaseCipher?.unregister(this);
        let raw;
        try {
          raw = state.tag ? host.cryptoCipherFinish(id,state.padding,state.tag) :
            host.cryptoCipherFinish(id,state.padding);
        } catch (err) {
          // Keep the Node error fields and a non-enumerable message for stream consumers.
          const reason = err.message;
          if (reason === "bad decrypt" || reason === "wrong final block length") {
            const code = reason === "bad decrypt" ? "ERR_OSSL_BAD_DECRYPT" : "ERR_OSSL_WRONG_FINAL_BLOCK_LENGTH";
            throw Object.assign(new Error(reason),{library:"Provider routines",reason,code});
          }
          if (reason === "Unsupported state or unable to authenticate data") throw new Error(reason);
          throw err;
        }
        if (state.gcm && !state.decrypt) {
          state.tag = asBuffer(raw);
          return encoded(state,Buffer.alloc(0),outputEncoding,true);
        }
        return encoded(state,asBuffer(raw),outputEncoding,true);
      }
      setAutoPadding(autoPadding) {
        const state = cipherStates.get(this);
        if (state.id === undefined) throw invalidState("setAutoPadding");
        state.padding = !!autoPadding;
        return this;
      }
      setAAD(data, options) {
        const state = cipherStates.get(this);
        cipherLength("plaintextLength",options?.plaintextLength ?? 0);
        if (!state.gcm || state.id === undefined || state.started) throw invalidState("setAAD");
        host.cryptoCipherAAD(state.id,false,keyBytes(data,options?.encoding,"buffer"));
        return this;
      }
      _transform(data, encoding, done) {
        let bytes;
        try { bytes = this.update(data,encoding); }
        catch (err) { done(err); return; }
        done(null,bytes);
      }
      _flush(done) {
        let bytes;
        try { bytes = this.final(); }
        catch (err) { done(err); return; }
        done(null,bytes);
      }
      _destroy(err, done) {
        const state = cipherStates.get(this);
        if (state?.id !== undefined) {
          releaseCipher?.unregister(this);
          host.cryptoCipherFinish(state.id);
          state.id = undefined;
        }
        done(err);
      }
    }
    function Cipheriv(name,key,iv,options) {
      return openCipher(new.target?.prototype ?? Cipheriv.prototype,false,name,key,iv,options);
    }
    function Decipheriv(name,key,iv,options) {
      return openCipher(new.target?.prototype ?? Decipheriv.prototype,true,name,key,iv,options);
    }
    function createCipheriv(name,key,iv,options) {
      return openCipher(Cipheriv.prototype,false,name,key,iv,options);
    }
    function createDecipheriv(name,key,iv,options) {
      return openCipher(Decipheriv.prototype,true,name,key,iv,options);
    }
    for (const ctor of [Cipheriv,Decipheriv]) {
      Object.setPrototypeOf(ctor.prototype,CipherStream.prototype);
      Object.setPrototypeOf(ctor,Transform);
    }
    Cipheriv.prototype.getAuthTag = function getAuthTag() {
      const state = cipherStates.get(this);
      if (!state?.tag || state.decrypt) throw invalidState("getAuthTag");
      return Buffer.from(state.tag);
    };
    Decipheriv.prototype.setAuthTag = function setAuthTag(tag, encoding) {
      const state = cipherStates.get(this);
      if (!state?.gcm || !state.decrypt || state.tag || state.id === undefined) throw invalidState("setAuthTag");
      const bytes = keyBytes(tag,encoding,"buffer");
      if (bytes.length !== state.length) throw invalidTag(bytes.length);
      state.tag = bytes;
      return this;
    };

    const cryptoMod = {
      getCiphers, getCipherInfo, createCipheriv, createDecipheriv, Cipheriv, Decipheriv,
      randomBytes, randomFill, randomFillSync, randomUUID, randomInt, timingSafeEqual,
      hash, createHash, createHmac, Hash, Hmac, KeyObject, createSecretKey, pbkdf2Sync, pbkdf2, hkdfSync, hkdf,
      getRandomValues: view => cryptoMod.webcrypto.getRandomValues(view),
      X509Certificate, webcrypto: globalThis.crypto, subtle: globalThis.crypto?.subtle,
      getHashes: () => Object.keys(sizes),
      getFips: () => 0,
    };
    modules["node:crypto"] = cryptoMod;
  }
}
