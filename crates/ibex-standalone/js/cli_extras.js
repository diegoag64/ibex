// Feature-gated node:crypto operations.
export function init(host, handle) {
  const { Buffer, modules } = handle._ctx;
  const {setPrototypeOf} = Object;
  const bufferPrototype = Buffer.prototype;

  // @ref LLP 0019.003#32-binary-data — byte consumers use the view's
  // exact byte range even when Buffer.from would convert each element.
  function toBuf(input, encoding) {
    if (ArrayBuffer.isView(input))
      return Buffer.from(new Uint8Array(input.buffer,input.byteOffset,input.byteLength));
    return typeof input === "string" ? Buffer.from(input,encoding) : Buffer.from(input);
  }

  // --- node:crypto (when Rust crypto ops are linked) ---
  if (typeof host.cryptoRandomBytes === "function") {
    // @ref LLP 0019.003#32-binary-data — a worker returns owned bytes.
    // The VM alone holds the destination view and writes the selected range.
    const maxBytes = 0x7fffffff, chunk = 1024 * 1024;
    function rangeError(name, expected, value) {
      let received = String(value);
      if (Number.isInteger(value) && Math.abs(value) > 0x100000000)
        received = received.replace(/\B(?=(\d{3})+(?!\d))/g, "_");
      return Object.assign(new RangeError('The value of "' + name + '" is out of range. It must be ' +
        expected + ". Received " + received), {code:"ERR_OUT_OF_RANGE"});
    }
    function byteCount(name, n, unit, max) {
      if (typeof n !== "number") throw invalid(name, "number", n);
      const bytes = n * unit;
      if (!(bytes >= 0 && bytes <= max)) throw rangeError(name, ">= 0 && <= " + max, bytes);
      return bytes;
    }
    function bufferSource(buf) {
      return buf instanceof ArrayBuffer || ArrayBuffer.isView(buf) ||
        (typeof SharedArrayBuffer === "function" && buf instanceof SharedArrayBuffer);
    }
    function fillView(buf, offset = 0, size) {
      if (!bufferSource(buf)) throw invalid("buf", "an instance of ArrayBuffer or ArrayBufferView", buf);
      const unit = buf.BYTES_PER_ELEMENT || 1;
      const start = Math.trunc(byteCount("offset", offset, unit, Math.min(maxBytes, buf.byteLength)));
      const count = size === undefined ? buf.byteLength - start : byteCount("size", size, unit, maxBytes);
      if (start + count > buf.byteLength)
        throw rangeError("size + offset", "<= " + buf.byteLength, start + count);
      return new Uint8Array(ArrayBuffer.isView(buf) ? buf.buffer : buf, (buf.byteOffset || 0) + start, count);
    }
    function fillSync(view) {
      for (let i = 0; i < view.length; i += chunk)
        view.set(host.cryptoRandomBytes(Math.min(chunk, view.length - i)), i);
    }
    function fillAsync(buf, view, cb) {
      if (typeof cb !== "function") throw invalid("callback","function",cb);
      const length = view.length;
      if (!length) { cb(null, buf); return; }
      let offset = 0;
      function next(err, bytes) {
        if (err) { cb(err); return; }
        // A caller may detach the backing buffer while a request is in flight.
        try { view.set(bytes, offset); } catch (e) { cb(e); return; }
        offset += bytes.length;
        if (offset === length) cb(null, buf);
        else request();
      }
      function request() {
        submit(host.cryptoRandomBytes, [Math.min(chunk, length - offset)], next, "RANDOMBYTESREQUEST", raw => raw);
      }
      request();
    }
    function randomFillSync(buf, offset, size) {
      fillSync(fillView(buf, offset, size));
      return buf;
    }
    function randomFill(buf, offset, size, cb) {
      if (typeof offset === "function") { cb = offset; offset = size = undefined; }
      else if (typeof size === "function") { cb = size; size = undefined; }
      fillAsync(buf, fillView(buf, offset, size), cb);
    }
    function randomBytes(size, cb) {
      const n = Math.trunc(byteCount("size", size, 1, maxBytes));
      if (n && n <= chunk) {
        if (cb === undefined) return setPrototypeOf(host.cryptoRandomBytes(n),bufferPrototype);
        return submit(host.cryptoRandomBytes, [n], cb, "RANDOMBYTESREQUEST", asBuffer);
      }
      if (cb !== undefined && typeof cb !== "function") throw invalid("callback","function",cb);
      const buf = Buffer.allocUnsafe(n);
      if (cb !== undefined) return fillAsync(buf, buf, cb);
      fillSync(buf);
      return buf;
    }

    function uuid(options, v7) {
      if (options !== undefined) {
        if (!options || typeof options !== "object" || Array.isArray(options))
          throw invalid("options", "object", options);
        const disable = options.disableEntropyCache;
        if (disable !== undefined && typeof disable !== "boolean")
          throw invalid("options.disableEntropyCache", "boolean", disable);
      }
      // The host draws fresh bytes on every call, including after a snapshot.
      return host.cryptoRandomUUID(v7);
    }
    function randomUUID(options) { return uuid(options, false); }
    function randomUUIDv7(options) { return uuid(options, true); }

    function randomInt(min, max, cb) {
      const single = max === undefined || typeof max === "function";
      if (single) { cb = max; max = min; min = 0; }
      if (cb !== undefined && typeof cb !== "function") throw invalid("callback","function",cb);
      if (!Number.isSafeInteger(min)) throw invalid("min", "a safe integer", min);
      if (!Number.isSafeInteger(max)) throw invalid("max", "a safe integer", max);
      if (max <= min) throw rangeError("max", 'greater than the value of "min" (' + min + ')', max);
      const span = max - min;
      if (span > 0xffffffffffff)
        throw rangeError(single ? "max" : "max - min", "<= 281474976710655", span);
      if (!cb) return min + host.cryptoRandomInt(span);
      submit(host.cryptoRandomInt, [span], cb, "RANDOMBYTESREQUEST",
        raw => min + asBuffer(raw).readUIntBE(0, 6));
    }

    function byteView(data) {
      if (data instanceof Uint8Array) return data;
      return ArrayBuffer.isView(data)
        ? new Uint8Array(data.buffer,data.byteOffset,data.byteLength)
        : new Uint8Array(data);
    }
    function timingSafeEqual(a, b) {
      if (!bufferSource(a) || !bufferSource(b)) {
        const name = !bufferSource(a) ? "buf1" : "buf2";
        throw Object.assign(new TypeError('The "' + name +
          '" argument must be an instance of ArrayBuffer, Buffer, TypedArray, or DataView.'),
          {code:"ERR_INVALID_ARG_TYPE"});
      }
      if (a.byteLength !== b.byteLength)
        throw cryptoError("ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH",
          "Input buffers must have the same byte length", RangeError);
      return host.cryptoTimingSafeEqual(byteView(a),byteView(b));
    }
    const { Transform, Writable } = modules["node:stream"];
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
    const keys = new WeakMap();
    handle._ctx.isKeyObject = key => secrets.has(key) || keys.has(key);
    class KeyObject {
      constructor() {
        throw valueError("The argument 'type' is invalid");
      }
      get type() { return keys.get(this)?.type ?? "secret"; }
      get [Symbol.toStringTag]() { return "KeyObject"; }
      equals(other) {
        if (!handle._ctx.isKeyObject(other)) throw invalid("otherKeyObject", "KeyObject", other);
        if (keys.get(this)?.type !== keys.get(other)?.type) return false;
        const a = secrets.get(this) ?? keys.get(this).spki;
        const b = secrets.get(other) ?? keys.get(other).spki;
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
    function secretKey(bytes) {
      const obj = Object.create(SecretKeyObject.prototype);
      secrets.set(obj, bytes);
      return obj;
    }
    function createSecretKey(key, encoding) {
      return secretKey(keyBytes(key, encoding));
    }
    function keyLength(type, options) {
      if (typeof type !== "string") throw invalid("type","string",type);
      if (!options || typeof options !== "object" || Array.isArray(options))
        throw invalid("options","object",options);
      const {length} = options;
      if (type === "hmac") return Math.floor(integer("options.length", length, 8, maxBytes) / 8);
      if (type !== "aes") throw valueError("The argument 'type' must be a supported key type. Received '" + type + "'");
      if (length !== 128 && length !== 192 && length !== 256)
        throw valueError("The property 'options.length' must be one of: 128, 192, 256. Received " +
          modules["node:util"].inspect(length));
      return length / 8;
    }
    function generateKeySync(type, options) {
      return secretKey(randomBytes(keyLength(type, options)));
    }
    function generateKey(type, options, callback) {
      if (typeof callback !== "function") throw invalid("callback","function",callback);
      const bytes = keyLength(type, options);
      if (bytes <= chunk) {
        submit(host.cryptoRandomBytes, [bytes], callback, "KEYGENREQUEST", raw => secretKey(asBuffer(raw)));
      } else {
        randomBytes(bytes, (err, raw) => callback(err, err ? undefined : secretKey(raw)));
      }
    }

    // @ref LLP 0019.003#32-binary-data — keep provider-validated encodings
    // in a private store. A derived public key retains only public bytes.
    function makeKey(info, wantPrivate) {
      if (!info || (wantPrivate && !info.secret))
        throw cryptoError("ERR_OSSL_UNSUPPORTED","Unsupported key or invalid key encoding");
      const obj = Object.create(wantPrivate ? PrivateKeyObject.prototype : PublicKeyObject.prototype);
      if (wantPrivate) {
        info.type = "private";
        keys.set(obj,info);
      } else {
        const {curve,public:point,spki,n,e} = info;
        keys.set(obj,{type:"public",curve,public:point,spki,n,e});
      }
      return obj;
    }
    const rsaFields = ["n","e","d","p","q","dp","dq","qi"];
    function encodeJwk(info) {
      if (info.curve === "RSA") {
        const jwk = {kty:"RSA"};
        for (const field of rsaFields) {
          if (Object.hasOwn(info,field)) jwk[field] = asBuffer(info[field]).toString("base64url");
        }
        return jwk;
      }
      const point = asBuffer(info.public), ed = info.curve === "Ed25519";
      const size = (point.length - 1) / 2;
      const d = info.secret && asBuffer(info.secret).toString("base64url");
      if (ed) {
        const x = point.toString("base64url");
        return d ? {crv:"Ed25519",d,x,kty:"OKP"} : {crv:"Ed25519",x,kty:"OKP"};
      }
      const jwk = {kty:"EC",x:point.subarray(1,1+size).toString("base64url"),
        y:point.subarray(1+size).toString("base64url"),crv:info.curve};
      if (d) jwk.d = d;
      return jwk;
    }
    class AsymmetricKeyObject extends KeyObject {
      get asymmetricKeyType() {
        const {curve} = keys.get(this);
        return curve === "RSA" ? "rsa" : curve === "Ed25519" ? "ed25519" : "ec";
      }
      get asymmetricKeyDetails() {
        const {curve,n,e} = keys.get(this);
        if (curve === "RSA") return {
          modulusLength:(n.length - 1) * 8 + 32 - Math.clz32(n[0]),
          publicExponent:BigInt("0x" + asBuffer(e).toString("hex")),
        };
        return curve === "Ed25519" ? {} : {namedCurve:curve === "P-256" ? "prime256v1" : "secp384r1"};
      }
      export(options) {
        if (!options || typeof options !== "object") throw invalid("options","object",options);
        const info = keys.get(this), {type,format} = options;
        if (info.secret && (options.cipher !== undefined || options.passphrase !== undefined))
          throw cryptoError("ERR_CRYPTO_UNSUPPORTED_OPERATION","Encrypted private key export is unavailable");
        if (format === "jwk") return encodeJwk(info);
        if (format !== "der" && format !== "pem") throw valueError("Invalid key format");
        if (type !== "pkcs1" && (info.secret ? type !== "pkcs8" && type !== "sec1" : type !== "spki"))
          throw valueError("The property 'options.type' is invalid. Received '" + type + "'");
        if (type === "pkcs1" && info.curve !== "RSA")
          throw cryptoError("ERR_CRYPTO_INCOMPATIBLE_KEY_OPTIONS","The selected key encoding pkcs1 can only be used for RSA keys.");
        const bytes = type === "pkcs1" ? info.secret ?? info.public : info[type];
        if (!bytes) throw cryptoError("ERR_CRYPTO_INCOMPATIBLE_KEY_OPTIONS",
          "The selected key encoding sec1 can only be used for EC keys.");
        if (format === "der") return Buffer.from(bytes);
        const label = (type === "pkcs1" ? "RSA " : type === "sec1" ? "EC " : "") +
          (info.secret ? "PRIVATE KEY" : "PUBLIC KEY");
        const body = asBuffer(bytes).toString("base64").match(/.{1,64}/g).join("\n");
        return "-----BEGIN " + label + "-----\n" + body + "\n-----END " + label + "-----\n";
      }
    }
    class PublicKeyObject extends AsymmetricKeyObject {}
    class PrivateKeyObject extends AsymmetricKeyObject {}

    function decodeJwk(jwk, wantPrivate) {
      const bad = () => cryptoError("ERR_CRYPTO_INVALID_JWK","Invalid JWK data",TypeError);
      if (jwk?.kty === "RSA") {
        const parts = [];
        for (const name of wantPrivate ? rsaFields : ["n","e"]) {
          const value = jwk[name];
          if (typeof value !== "string" || !value.length) throw bad();
          const part = Buffer.from(value,"base64url");
          if (!part.length) throw bad();
          parts.push(part);
        }
        const info = host.cryptoImportKey("RSA-JWK",...parts);
        if (!info) throw bad();
        return info;
      }
      const curve = jwk?.crv, ed = curve === "Ed25519";
      if ((!ed && curve !== "P-256" && curve !== "P-384") || jwk.kty !== (ed ? "OKP" : "EC"))
        throw bad();
      const size = curve === "P-384" ? 48 : 32;
      function field(value) {
        if (typeof value !== "string") throw bad();
        const bytes = Buffer.from(value,"base64url");
        if (bytes.length !== size) throw bad();
        return bytes;
      }
      const x = field(jwk.x), point = ed ? x : Buffer.concat([Buffer.of(4),x,field(jwk.y)]);
      const info = wantPrivate ? host.cryptoImportKey("private-"+curve,field(jwk.d)) :
        host.cryptoImportKey(curve,point);
      if (!info || !timingSafeEqual(point,info.public)) throw bad();
      return info;
    }
    function wrongKey(type) {
      return cryptoError("ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE",
        "Invalid key object type " + type + ", expected private.",TypeError);
    }
    function readKey(input, wantPrivate, forSignature) {
      const wrapped = input && typeof input === "object" && !handle._ctx.isKeyObject(input) && "key" in input;
      const key = wrapped ? input.key : input;
      if (handle._ctx.isKeyObject(key)) {
        if (wantPrivate && !forSignature) throw invalid("key","string or a buffer source",key);
        if (secrets.has(key) || ((!forSignature || wantPrivate) && keys.get(key).type !== "private"))
          throw wrongKey(keys.get(key)?.type ?? "secret");
        return keys.get(key);
      }
      const format = wrapped ? input.format ?? "pem" : "pem";
      if (format === "jwk") return decodeJwk(key,wantPrivate);
      const bytes = keyBytes(key,wrapped ? input.encoding : undefined);
      if (format === "pem") return host.cryptoImportKey("pem",bytes);
      if (format !== "der") throw valueError("Invalid key format");
      const type = input.type;
      if (type === "pkcs1") return host.cryptoImportKey(wantPrivate ? "pkcs1-private" : "pkcs1",bytes);
      if (type !== "pkcs8" && type !== "sec1" && (wantPrivate || type !== "spki"))
        throw valueError("Invalid key type");
      return host.cryptoImportKey(type,bytes);
    }
    function createPrivateKey(key) { return makeKey(readKey(key,true,false),true); }
    function createPublicKey(key) { return makeKey(readKey(key,false,false),false); }

    function generationCurve(type, options) {
      if (type === "ed25519") return "Ed25519";
      if (type === "rsa") {
        const bits = integer("options.modulusLength", options?.modulusLength, 0, 0xffffffff);
        if (![2048,3072,4096,8192].includes(bits))
          throw cryptoError("ERR_CRYPTO_UNSUPPORTED_OPERATION","Unsupported RSA modulus length");
        const exp = options.publicExponent;
        if (exp !== undefined && integer("options.publicExponent",exp,0,0xffffffff) !== 65537)
          throw cryptoError("ERR_CRYPTO_UNSUPPORTED_OPERATION","Unsupported RSA public exponent");
        return "RSA-" + bits;
      }
      if (type !== "ec") throw valueError("Unsupported key type");
      if (options?.paramEncoding !== undefined && options.paramEncoding !== "named")
        throw valueError("Unsupported EC parameter encoding");
      switch (options?.namedCurve) {
        case "prime256v1": case "secp256r1": case "P-256": return "P-256";
        case "secp384r1": case "P-384": return "P-384";
        default: throw cryptoError("ERR_CRYPTO_INVALID_CURVE","Invalid EC curve name");
      }
    }
    function keyPair(raw, options) {
      const priv = makeKey(host.cryptoImportKey("pkcs8",raw),true), pub = createPublicKey(priv);
      return {
        publicKey:options?.publicKeyEncoding ? pub.export(options.publicKeyEncoding) : pub,
        privateKey:options?.privateKeyEncoding ? priv.export(options.privateKeyEncoding) : priv,
      };
    }
    function generateKeyPairSync(type, options) {
      return keyPair(host.cryptoGenerateKey(generationCurve(type,options)),options);
    }
    function generateKeyPair(type, options, callback) {
      if (typeof options === "function") { callback = options; options = undefined; }
      if (typeof callback !== "function") throw invalid("callback","function",callback);
      const encoding = opts => opts && {
        type:opts.type,format:opts.format,cipher:opts.cipher,passphrase:opts.passphrase,
      };
      const formats = {publicKeyEncoding:encoding(options?.publicKeyEncoding),
        privateKeyEncoding:encoding(options?.privateKeyEncoding)};
      submit(host.cryptoGenerateKey,[generationCurve(type,options)],(err,raw) => {
        if (err) return callback(err);
        let pair;
        try { pair = keyPair(raw,formats); } catch (e) { return callback(e); }
        callback(null,pair.publicKey,pair.privateKey);
      },"KEYPAIRGENREQUEST",bytes => bytes);
    }

    Object.defineProperty(generateKeyPair,Symbol.for("nodejs.util.promisify.custom"),{
      configurable:true,
      value:(type,options) => new Promise((resolve,reject) =>
        generateKeyPair(type,options,(err,publicKey,privateKey) =>
          err ? reject(err) : resolve({publicKey,privateKey}))),
    });

    // @ref LLP 0019.003#32-binary-data — public APIs select the padding.
    // Only canonical encodings and owned byte ranges reach the provider.
    const constants = host.constants("crypto");
    for (const name of Object.keys(constants))
      Object.defineProperty(constants,name,{writable:false,configurable:false});

    function diffieHellman(options, callback) {
      if (!options || typeof options !== "object" || Array.isArray(options))
        throw invalid("options","object",options);
      const {privateKey, publicKey} = options;
      const priv = keys.get(privateKey), pub = keys.get(publicKey);
      if (!priv) throw valueError("The property 'options.privateKey' is invalid");
      if (priv.type !== "private") throw wrongKey(priv.type);
      if (!pub) throw valueError("The property 'options.publicKey' is invalid");
      if (privateKey.asymmetricKeyType === "ec" && publicKey.asymmetricKeyType === "ec" && priv.curve !== pub.curve)
        throw cryptoError("ERR_OSSL_MISMATCHING_DOMAIN_PARAMETERS","Mismatching domain parameters");
      if (priv.curve !== pub.curve || (priv.curve !== "P-256" && priv.curve !== "P-384"))
        throw cryptoError("ERR_CRYPTO_INCOMPATIBLE_KEY", "Incompatible key types for Diffie-Hellman: " +
          privateKey.asymmetricKeyType + " and " + publicKey.asymmetricKeyType);
      const args = [priv.curve,priv.secret,pub.public];
      if (callback === undefined) return asBuffer(host.cryptoAgree(...args));
      submit(host.cryptoAgree,args,callback,"DERIVEBITSREQUEST",asBuffer);
    }

    function rsaCipher(decrypt, key, buffer) {
      const info = readKey(key,decrypt,true);
      if (!info || info.curve !== "RSA" || (decrypt && !info.secret))
        throw cryptoError("ERR_OSSL_UNSUPPORTED","Expected an RSA key");
      const padding = key.padding ?? constants.RSA_PKCS1_OAEP_PADDING;
      if (padding !== constants.RSA_PKCS1_OAEP_PADDING && (decrypt || padding !== constants.RSA_PKCS1_PADDING))
        throw valueError("Unsupported RSA padding");
      const hash = padding === constants.RSA_PKCS1_PADDING ? "" : kdfAlgorithm(key.oaepHash ?? "sha1");
      if (hash && !["sha1","sha256","sha384","sha512"].includes(hash))
        throw cryptoError("ERR_CRYPTO_UNSUPPORTED_OPERATION","Unsupported OAEP hash");
      const bytes = keyBytes(buffer,key.encoding,"buffer");
      const raw = key.oaepLabel;
      const label = raw === undefined ? Buffer.alloc(0) : keyBytes(raw,key.encoding,"key.oaepLabel");
      if (!decrypt) return asBuffer(host.cryptoPublicEncrypt(hash,info.spki,bytes,label));
      try { return asBuffer(host.cryptoPrivateDecrypt(hash,info.pkcs8,bytes,label)); }
      catch (err) {
        if (err.message !== "RSA decryption failed") throw err;
        throw cryptoError("ERR_OSSL_RSA_OAEP_DECODING_ERROR","RSA OAEP decoding failed");
      }
    }
    function publicEncrypt(key, buffer) { return rsaCipher(false,key,buffer); }
    function privateDecrypt(key, buffer) { return rsaCipher(true,key,buffer); }

    function signatureAlgorithm(name) {
      return kdfAlgorithm(typeof name === "string" ? name.replace(/^rsa-/i,"") : name);
    }
    function signatureRequest(signing, algorithm, data, key, signature, callback, prehashed) {
      const info = readKey(key,signing,true);
      if (!info || (signing && !info.secret))
        throw cryptoError("ERR_OSSL_UNSUPPORTED","Unsupported key or invalid key encoding");
      const encoding = key?.dsaEncoding ?? "der";
      if (encoding !== "der" && encoding !== "ieee-p1363") throw valueError("Invalid dsaEncoding");
      let digest = algorithm == null ? "sha256" : signatureAlgorithm(algorithm);
      let mode = encoding === "ieee-p1363";
      if (info.curve === "RSA") {
        const padding = key.padding ?? constants.RSA_PKCS1_PADDING;
        if (padding !== constants.RSA_PKCS1_PADDING && padding !== constants.RSA_PKCS1_PSS_PADDING)
          throw valueError("Unsupported RSA signature padding");
        mode = padding === constants.RSA_PKCS1_PSS_PADDING ?
          integer("saltLength",key.saltLength ?? constants.RSA_PSS_SALTLEN_AUTO,-2,65535) : undefined;
      }
      if (info.curve === "Ed25519") {
        if (prehashed || algorithm != null) throw cryptoError("ERR_OSSL_INVALID_DIGEST","Invalid digest");
        digest = "";
      }
      const args = [info.curve,signing ? info.secret : info.public,data,digest,mode,prehashed];
      if (!signing) args.push(signature);
      const operation = signing ? host.cryptoSign : host.cryptoVerify;
      const convert = signing ? asBuffer : bytes => bytes[0] === 1;
      if (callback === undefined) return convert(operation(...args));
      submit(operation,args,callback,signing ? "SIGNREQUEST" : "VERIFYREQUEST",convert);
    }
    function sign(algorithm, data, key, callback) {
      return signatureRequest(true,algorithm,keyBytes(data,undefined,"data"),key,undefined,callback,false);
    }
    function verify(algorithm, data, key, signature, callback) {
      return signatureRequest(false,algorithm,keyBytes(data,undefined,"data"),key,
        keyBytes(signature,undefined,"signature"),callback,false);
    }

    // A caller can finish the Writable and only then supply the key. Feed
    // the digest as data arrives, and consume it exactly once at sign/verify.
    const signatureHashes = new WeakMap();
    class SignatureStream extends Writable {
      update(data, encoding) {
        signatureHashes.get(this).hash.update(data,encoding);
        return this;
      }
      _write(data, encoding, done) {
        try { this.update(data,encoding); } catch (err) { done(err); return; }
        done();
      }
    }
    function signatureStream(proto, algorithm, options) {
      const stream = Object.create(proto);
      Writable.call(stream,options);
      const name = signatureAlgorithm(algorithm);
      signatureHashes.set(stream,{name,hash:createHash(name)});
      return stream;
    }
    function Sign(algorithm, options) {
      return signatureStream(new.target?.prototype ?? Sign.prototype,algorithm,options);
    }
    function Verify(algorithm, options) {
      return signatureStream(new.target?.prototype ?? Verify.prototype,algorithm,options);
    }
    for (const ctor of [Sign,Verify]) {
      Object.setPrototypeOf(ctor.prototype,SignatureStream.prototype);
      Object.setPrototypeOf(ctor,Writable);
    }
    Sign.prototype.sign = function sign(key, encoding) {
      const {name,hash} = signatureHashes.get(this);
      const result = signatureRequest(true,name,hash.digest(),key,undefined,undefined,true);
      return encoding && encoding !== "buffer" ? result.toString(encoding) : result;
    };
    Verify.prototype.verify = function verify(key, signature, encoding) {
      const {name,hash} = signatureHashes.get(this);
      return signatureRequest(false,name,hash.digest(),key,
        keyBytes(signature,encoding,"signature"),undefined,true);
    };
    function createSign(algorithm, options) { return new Sign(algorithm,options); }
    function createVerify(algorithm, options) { return new Verify(algorithm,options); }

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
      if (Object.hasOwn(sizes,name) && kind !== "hmac") return name;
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
      if (ArrayBuffer.isView(data)) return byteView(data);
      if (typeof data !== "string") throw invalid("data", "string or an instance of Buffer, TypedArray, or DataView", data);
      if (typeof enc === "string" && enc.toLowerCase() === "hex" && data.length % 2)
        throw valueError("The argument 'encoding' is invalid for data of length " + data.length + ". Received 'hex'");
      return handle._ctx.encodeString(data,enc && Buffer.isEncoding(enc) ? enc : undefined);
    }
    function asBuffer(raw) { return Buffer.from(raw.buffer,raw.byteOffset,raw.byteLength); }
    // @ref LLP 0019.003#32-binary-data — each digest result owns a fresh
    // exact view. Keep asBuffer for state that may still be referenced.
    function digestResult(raw) {
      return typeof raw === "string" ? raw : setPrototypeOf(raw,bufferPrototype);
    }
    function hash(name, data, options = "hex") {
      const alg = algorithm(name, "once");
      if (typeof options !== "string" && (!options || typeof options !== "object" || Array.isArray(options)))
        throw invalid("options", "object", options);
      let enc = typeof options === "string" ? options : options.outputEncoding;
      if (enc === undefined) enc = "hex";
      if (typeof enc !== "string") throw invalid("outputEncoding", "string", enc);
      if (enc && enc !== "hex" && enc !== "buffer" && !Buffer.isEncoding(enc))
        throw valueError("The argument 'outputEncoding' is invalid. Received '" + enc + "'");
      const result = digestResult(host.cryptoHash(alg, inputBytes(data), digestLength(alg,options,true), enc === "hex"));
      return typeof result === "string" || enc === "buffer" ? result : result.toString(enc || "utf8");
    }

    // @ref LLP 0019.003#32-binary-data — the stream and update() advance
    // one Rust digest. Finalization releases it even if the JS object lives on.
    const states = new WeakMap();
    const cleanup = typeof FinalizationRegistry === "function" ?
      new FinalizationRegistry(id => host.cryptoHashFinish(id)) : null;
    function finalized() {
      return Object.assign(new Error("Digest already called"), {code:"ERR_CRYPTO_HASH_FINALIZED"});
    }
    function close(stream, state, len, hex = false) {
      const id = state.id;
      state.id = undefined;
      cleanup?.unregister(stream);
      if (len === undefined) host.cryptoHashFinish(id);
      else {
        return digestResult(host.cryptoHashFinish(id,len,hex));
      }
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
        const result = state.id !== undefined ? close(this,state,state.length,enc === "hex") : state.result ?? Buffer.alloc(0);
        state.done = true;
        state.result = undefined;
        if (typeof result === "string") return result;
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
      handle._ctx.initTransform(stream,options && typeof options === "object" ? options : undefined);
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
      const {cb, convert, owner} = pending.get(id);
      pending.delete(id);
      Reflect.apply(cb,owner,[err,err ? undefined : convert(bytes)]);
    };
    function submit(operation, args, cb, resource, convert, owner) {
      if (typeof cb !== "function") throw invalid("callback","function",cb);
      const id = ++sequence;
      const callback = handle._ctx.turn(cb);
      const bound = handle._ctx.captureCallback?.(callback,resource,false,owner) || callback;
      operation(...args,id);
      pending.set(id,{cb:bound,convert,owner});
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
    // @ref LLP 0019.003#43-async-context — give each derivation its own
    // resource. A rejected argument must not publish a job.
    class PBKDF2Job {}
    class HKDFJob {}
    class ScryptJob {}
    function pbkdf2Sync(password, salt, iterations, length, digest) {
      const args = pbkdfArgs(password,salt,iterations,length,digest);
      handle._ctx.initSyncJob("PBKDF2REQUEST",PBKDF2Job);
      return asBuffer(host.cryptoPbkdf2(...args));
    }
    function pbkdf2(password, salt, iterations, length, digest, cb) {
      if (typeof digest === "function") digest = undefined;
      const args = pbkdfArgs(password,salt,iterations,length,digest);
      submit(host.cryptoPbkdf2,args,cb,"PBKDF2REQUEST",asBuffer,new PBKDF2Job());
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
      const args = hkdfArgs(digest,ikm,salt,info,length);
      handle._ctx.initSyncJob("DERIVEBITSREQUEST",HKDFJob);
      return asArrayBuffer(host.cryptoHkdf(...args));
    }
    function hkdf(digest, ikm, salt, info, length, cb) {
      const args = hkdfArgs(digest,ikm,salt,info,length);
      submit(host.cryptoHkdf,args,cb,"DERIVEBITSREQUEST",asArrayBuffer,new HKDFJob());
    }

    // @ref LLP 0019.003#32-binary-data — Node accepts either name per
    // parameter. Validate the value read after checking for presence.
    function scryptOption(options, short, long, fallback) {
      const present = options?.[short] !== undefined;
      const value = present ? integer(short,options[short],0,0xffffffff) : fallback;
      if (options?.[long] === undefined) return value || fallback;
      if (present) throw cryptoError("ERR_INCOMPATIBLE_OPTION_PAIR",
        'Option "' + short + '" cannot be used in combination with option "' + long + '"',TypeError);
      return integer(long,options[long],0,0xffffffff) || fallback;
    }
    function scryptArgs(password, salt, length, options, cb) {
      for (const [name,value] of [["password",password],["salt",salt]]) {
        if (typeof value !== "string" && !bufferSource(value))
          throw invalid(name,"string or an instance of ArrayBuffer, Buffer, TypedArray, or DataView",value);
      }
      integer("keylen",length,0,maxBytes);
      const n = scryptOption(options,"N","cost",16384);
      const r = scryptOption(options,"r","blockSize",8);
      const p = scryptOption(options,"p","parallelization",1);
      const limit = (options?.maxmem !== undefined &&
        integer("maxmem",options.maxmem,0,Number.MAX_SAFE_INTEGER)) || 32 * 1024 * 1024;
      if (arguments.length === 5 && typeof cb !== "function") throw invalid("callback","function",cb);
      if (n < 2 || (n & (n - 1)))
        throw cryptoError("ERR_CRYPTO_INVALID_SCRYPT_PARAMS","Invalid scrypt params",RangeError);
      // Node accounts for two scratch blocks, one more than AWS-LC.
      // scrypt-kdf checks the complete public diagnostic on rejection.
      if ((r === 1 && n >= 65536) || r * p >= 2 ** 30 || 128 * r * (n + p + 2) > limit)
        throw cryptoError("ERR_CRYPTO_INVALID_SCRYPT_PARAMS",
          "Invalid scrypt params: error:030000AC:digital envelope routines::memory limit exceeded",RangeError);
      return [keyBytes(password,undefined,"password"),keyBytes(salt,undefined,"salt"),length,n,r,p,limit];
    }
    function scryptSync(password, salt, length, options = undefined) {
      const args = scryptArgs(password,salt,length,options);
      handle._ctx.initSyncJob("SCRYPTREQUEST",ScryptJob);
      return asBuffer(host.cryptoScrypt(...args));
    }
    function scrypt(password, salt, length, options, cb = undefined) {
      if (cb === undefined) { cb = options; options = undefined; }
      const args = scryptArgs(password,salt,length,options,cb);
      submit(host.cryptoScrypt,args,cb,"SCRYPTREQUEST",asBuffer,new ScryptJob());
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
    function legacyName(text) {
      const result = Object.create(null);
      for (const field of text.split(/\n| \+ /)) {
        const i = field.indexOf("=");
        if (i < 1) continue;
        const key = field.slice(0,i);
        const value = field.slice(i+1).replace(/\\([,+"\\<>;=# ])/g,"$1");
        if (result[key] === undefined) result[key] = value;
        else result[key] = [].concat(result[key],value);
      }
      return result;
    }
    function legacyAccess(text) {
      if (!text) return;
      const result = Object.create(null);
      for (const field of text.split("\n")) {
        const i = field.indexOf(":");
        if (i < 1) continue;
        const value = field.slice(i+1);
        (result[field.slice(0,i)] ??= []).push(value.startsWith('"') ? JSON.parse(value) : value);
      }
      return result;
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
      get publicKey() {
        return this.#data.publicKey ??= makeKey(host.cryptoImportKey("certificate",this.#data.bytes),false);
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
      // @ref LLP 0019.003#32-binary-data — TLS legacy objects use
      // fresh buffers, even after a caller edits the cached raw view.
      toLegacyObject() {
        const data = this.#data;
        const result = {
          subject:legacyName(data.subject),issuer:legacyName(data.issuer),
          subjectaltname:data.subjectAltName,infoAccess:legacyAccess(data.infoAccess),
          ca:data.ca,modulus:undefined,exponent:undefined,
          pubkey:data.pubkey && Buffer.from(data.pubkey),bits:undefined,
          asn1Curve:undefined,nistCurve:undefined,
          valid_from:data.validFrom,valid_to:data.validTo,
          fingerprint:this.fingerprint,fingerprint256:this.fingerprint256,
          fingerprint512:this.fingerprint512,ext_key_usage:data.keyUsage?.slice(),
          serialNumber:data.serialNumber,raw:Buffer.from(data.bytes),
        };
        if (data.modulus?.length) {
          result.modulus = asBuffer(data.modulus).toString("hex").toUpperCase();
          result.bits = (data.modulus.length-1)*8 + 32-Math.clz32(data.modulus[0]);
          result.exponent = "0x" + (asBuffer(data.exponent).toString("hex").replace(/^0+/,"") || "0");
        } else if (data.curve) {
          const curve = {
            "1.2.840.10045.3.1.7":["prime256v1","P-256",256],
            "1.3.132.0.34":["secp384r1","P-384",384],
            "1.3.132.0.35":["secp521r1","P-521",521],
            "1.3.132.0.10":["secp256k1",undefined,256],
          }[data.curve];
          if (curve) [result.asn1Curve,result.nistCurve,result.bits] = curve;
        }
        return result;
      }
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
          throw cryptoError("ERR_OUT_OF_RANGE",'The value of "options.'+field+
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
    function cryptoError(code, message, Type = Error) {
      return Object.assign(new Type(message), {code});
    }
    function invalidState(method) {
      return cryptoError("ERR_CRYPTO_INVALID_STATE","Invalid state" + (method ? " for operation "+method : ""));
    }
    function invalidTag(length) {
      return cryptoError("ERR_CRYPTO_INVALID_AUTH_TAG","Invalid authentication tag length: "+length,TypeError);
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
      if (!info) throw cryptoError("ERR_CRYPTO_UNKNOWN_CIPHER","Unknown cipher");
      const gcm = info.mode === "gcm";
      if (gcm ? !vector.length || vector.length > 128 : vector.length !== (info.ivLength ?? 0))
        throw cryptoError("ERR_CRYPTO_INVALID_IV","Invalid initialization vector",TypeError);
      if (raw.length !== info.keyLength)
        throw cryptoError("ERR_CRYPTO_INVALID_KEYLEN","Invalid key length",RangeError);
      const length = cipherLength("authTagLength",options?.authTagLength ?? 16);
      if (gcm && ![4,8,12,13,14,15,16].includes(length)) throw invalidTag(length);
      const stream = Object.create(proto);
      handle._ctx.initTransform(stream,options && typeof options === "object" ? options : undefined);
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
      diffieHellman, publicEncrypt, privateDecrypt,
      createPrivateKey, createPublicKey, generateKeyPairSync, generateKeyPair,
      sign, verify, createSign, createVerify, Sign, Verify,
      getCiphers, getCipherInfo, createCipheriv, createDecipheriv, Cipheriv, Decipheriv,
      randomBytes, randomFill, randomFillSync, randomUUID, randomUUIDv7, randomInt, timingSafeEqual,
      generateKey, generateKeySync,
      hash, createHash, createHmac, Hash, Hmac, KeyObject, createSecretKey, pbkdf2Sync, pbkdf2, hkdfSync, hkdf,
      scrypt, scryptSync,
      getRandomValues: view => cryptoMod.webcrypto.getRandomValues(view),
      X509Certificate, webcrypto: globalThis.crypto, subtle: globalThis.crypto?.subtle,
      getHashes: () => Object.keys(sizes),
      getFips: () => 0,
    };
    Object.defineProperty(cryptoMod, "constants", {value:constants,enumerable:true});
    for (const name of ["pseudoRandomBytes", "rng", "prng"]) {
      let fn;
      Object.defineProperty(cryptoMod, name, {
        configurable:true,
        get() {
          const {proc} = handle._ctx;
          if (!handle._ctx.pendingDeprecation)
            return randomBytes;
          return fn ??= function(size, cb) {
            if (!proc.noDeprecation) warn("DEP0115", "crypto." + name + " is deprecated.");
            return randomBytes(size, cb);
          };
        },
        set(value) {
          Object.defineProperty(cryptoMod, name, {value, writable:true, configurable:true});
        }
      });
    }
    modules["node:crypto"] = cryptoMod;
  }
}
