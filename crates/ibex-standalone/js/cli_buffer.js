// @ref LLP 0019.003#3-built-in-identity-and-discovery — one Buffer class for globals, streams and node:buffer.
export function init(standalone = false, heapLimit = 0x7fffffff) {
  // @ref LLP 0019.003#63-script-contexts — keep the private codec usable
  // after a context replaces its public typed array constructors.
  const {Array,ArrayBuffer,DataView,Math,Number,Object,SharedArrayBuffer,String,Symbol,SyntaxError,Uint8Array,Uint32Array} = globalThis;
  // @ref LLP 0019.003#32-binary-data — capture before userland can replace the codecs.
  const {setPrototypeOf} = Object;
  const {toHex, toBase64} = Uint8Array.prototype;
  const {fromHex, fromBase64} = Uint8Array;
  const urlOptions = {alphabet:"base64url", omitPadding:true};
  const _te = new TextEncoder();
  const _td = new TextDecoder("utf-8", { ignoreBOM: true });

  function toUtf8Bytes(str) { return _te.encode(String(str)); }

  function encodeHex(bytes) {
    if (toHex && viewTag.call(bytes) === "Uint8Array") return toHex.call(bytes);
    let out = "";
    for (let i = 0; i < bytes.length; i++) {
      const b = bytes[i];
      out += (b < 16 ? "0" : "") + b.toString(16);
    }
    return out;
  }

  function hexDigit(code) {
    if (code >= 48 && code <= 57) return code - 48;
    code |= 32;
    return code >= 97 && code <= 102 ? code - 87 : -1;
  }
  function decodeHex(str) {
    const clean = String(str);
    if (!host?.bufferDecode && fromHex) {
      try { return fromHex(clean); }
      catch (e) { if (!(e instanceof SyntaxError)) throw e; }
    }
    // Node truncates at the first invalid pair, including an odd trailing digit.
    const len = clean.length >> 1;
    const out = new Uint8Array(len);
    for (let i = 0; i < len; i++) {
      const high = hexDigit(clean.charCodeAt(i * 2) & 255);
      const low = hexDigit(clean.charCodeAt(i * 2 + 1) & 255);
      if (high < 0 || low < 0) return out.subarray(0, i);
      out[i] = high * 16 + low;
    }
    return out;
  }

  const _b64Lut = new Int8Array(128).fill(-1);
  for (let i = 0; i < 26; i++) {
    _b64Lut[65 + i] = i;
    _b64Lut[97 + i] = 26 + i;
  }
  for (let i = 0; i < 10; i++) _b64Lut[48 + i] = 52 + i;
  _b64Lut[43] = 62;
  _b64Lut[45] = 62;
  _b64Lut[47] = 63;
  _b64Lut[95] = 63;

  function encodeBase64(bytes) {
    if (toBase64 && viewTag.call(bytes) === "Uint8Array") return toBase64.call(bytes);
    let bin = "";
    for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin);
  }

  function encodeBase64Url(bytes) {
    if (toBase64 && viewTag.call(bytes) === "Uint8Array") return toBase64.call(bytes,urlOptions);
    return encodeBase64(bytes).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }

  function decodeBase64(str, url) {
    const s = String(str);
    if (!host?.bufferDecode && fromBase64) {
      try { return fromBase64(s,url ? urlOptions : undefined); }
      catch (e) { if (!(e instanceof SyntaxError)) throw e; }
    }
    // Keep the permissive mixed-alphabet, invalid-byte and padding rules.
    const out = new Uint8Array(Math.floor((s.length * 3) / 4));
    let outLen = 0;
    let buf = 0;
    let count = 0;
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i) & 255;
      if (c === 61) break;
      if (c >= 128) continue;
      const v = _b64Lut[c];
      if (v < 0) continue;
      buf = (buf << 6) | v;
      count++;
      if (count === 4) {
        out[outLen++] = (buf >>> 16) & 0xff;
        out[outLen++] = (buf >>> 8) & 0xff;
        out[outLen++] = buf & 0xff;
        buf = 0;
        count = 0;
      }
    }
    if (count === 2) {
      out[outLen++] = (buf >>> 4) & 0xff;
    } else if (count === 3) {
      out[outLen++] = (buf >>> 10) & 0xff;
      out[outLen++] = (buf >>> 2) & 0xff;
    }
    return outLen === out.length ? out : out.subarray(0, outLen);
  }

  function encodeUtf16le(str) {
    const s = String(str);
    const out = new Uint8Array(s.length * 2);
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
      out[i * 2] = c & 0xff;
      out[i * 2 + 1] = c >>> 8;
    }
    return out;
  }

  function decodeUtf16le(bytes) {
    let out = "";
    const n = bytes.length & ~1;
    for (let i = 0; i < n; i += 2) out += String.fromCharCode(bytes[i] | (bytes[i + 1] << 8));
    return out;
  }

  function decodeLatin1(bytes) {
    let out = "";
    for (let i = 0; i < bytes.length; i++) out += String.fromCharCode(bytes[i]);
    return out;
  }

  function encodeLatin1(str) {
    const s = String(str);
    const out = new Uint8Array(s.length);
    for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i) & 0xff;
    return out;
  }

  function encodingName(enc) {
    if (enc === "utf8" || enc === "hex" || enc === "base64" || enc === "ascii"
        || enc === "latin1" || enc === "utf16le" || enc === "base64url") return enc;
    const e = String(enc).toLowerCase();
    if (e === "utf8" || e === "utf-8") return "utf8";
    if (e === "utf16le" || e === "utf-16le" || e === "ucs2" || e === "ucs-2") return "utf16le";
    if (e === "latin1" || e === "binary") return "latin1";
    if (e === "ascii") return "ascii";
    if (e === "hex") return "hex";
    if (e === "base64") return "base64";
    if (e === "base64url") return "base64url";
  }
  function normEnc(enc) {
    return enc ? encodingName(enc) || "utf8" : "utf8";
  }
  function requireEncoding(enc) {
    if (enc === undefined) return "utf8";
    const known = encodingName(enc);
    if (!known) throw Object.assign(new TypeError("Unknown encoding: " + enc), {code:"ERR_UNKNOWN_ENCODING"});
    return known;
  }

  function rawBuffer(value) {
    return value instanceof ArrayBuffer ||
      (typeof SharedArrayBuffer !== "undefined" && value instanceof SharedArrayBuffer);
  }

  // @ref LLP 0019.003#32-binary-data — a public Buffer can be called
  // without new. Internal construction and typed array species must not
  // run its argument dispatch or emit an application warning.
  let host, proc, modules, pendingDeprecation, warned = false;
  function Buffer(value, encodingOrOffset, length) {
    if (standalone && !warned && proc && !proc.noDeprecation &&
        (pendingDeprecation() ||
         !host.callSites(6).some(site => /(?:^|[\\/])node_modules[\\/]/.test(site.scriptName)))) {
      warned = true;
      proc.emitWarning("Buffer() is deprecated due to security and usability issues. Please use the " +
        "Buffer.alloc(), Buffer.allocUnsafe(), or Buffer.from() methods instead.", "DeprecationWarning", "DEP0005");
    }
    if (typeof value !== "number") return Buffer.from(value, encodingOrOffset, length);
    if (typeof encodingOrOffset === "string") invalidType("string","of type string",value);
    return Buffer.alloc(value);
  }

  // @ref LLP 0019.003#45-worker-threads — a shared slab must never be
  // detached underneath a sibling view. Keep the marking set private.
  const marked = new WeakSet();
  // install_cli_host can also be called on a VM frozen by its caller.
  // Keep independent storage when direct transfers cannot be guarded.
  const pooling = standalone && !Object.isFrozen(ArrayBuffer.prototype);
  if (pooling) {
    for (const name of ["transfer","transferToFixedLength"]) {
      const transfer = ArrayBuffer.prototype[name];
      Object.defineProperty(ArrayBuffer.prototype,name,{value:{
        [name](...args) {
          if (marked.has(this)) throw new TypeError("ArrayBuffer is not detachable and could not be cloned.");
          return Reflect.apply(transfer,this,args);
        },
      }[name]});
    }
  }
  function attach(bridge, process, builtins, pending) {
    host = bridge;
    pendingDeprecation = pending;
    proc = process;
    modules = builtins;
    return Object.freeze({add: value => { marked.add(value); }, has: value => marked.has(value)});
  }
  function sizeOf(size) {
    if (typeof size !== "number") invalidType("size","of type number",size);
    if (!(size >= 0 && size <= bufferConstants.MAX_LENGTH))
      bufferRange("size",">= 0 && <= " + bufferConstants.MAX_LENGTH,size);
    if (size >= heapLimit)
      throw Object.assign(new RangeError("Array buffer allocation failed"), {code:"ERR_MEMORY_ALLOCATION_FAILED"});
    return Math.trunc(size);
  }
  // @ref LLP 0019.003#32-binary-data — reserve before reading array
  // elements. Their getters may recursively allocate from the same pool.
  let pool, cursor = 0;
  function allocate(size, owned) {
    const n = sizeOf(size);
    const capacity = Buffer.poolSize;
    if (!pooling || !n || !Number.isSafeInteger(capacity) || capacity <= 0 ||
        capacity >= heapLimit || n >= (capacity >>> 1)) {
      // @ref LLP 0019.003#32-binary-data — only the private host decoder
      // supplies fresh, exact storage. A caller's view always gets copied.
      return owned ? setPrototypeOf(owned,FastBuffer.prototype) : new FastBuffer(n);
    }
    if (!pool || n > pool.byteLength - cursor) {
      pool = new ArrayBuffer(capacity);
      marked.add(pool);
      cursor = 0;
    }
    const out = new FastBuffer(pool,cursor,n);
    cursor += Math.ceil(n / 8) * 8;
    if (owned) out.set(owned);
    return out;
  }
  function copyArray(source) {
    const out = allocate(source.length ?? 0);
    if (out.length) out.set(source);
    return out;
  }
  const abLength = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,"byteLength").get;
  const sabLength = SharedArrayBuffer && Object.getOwnPropertyDescriptor(SharedArrayBuffer.prototype,"byteLength").get;
  function outside(key) {
    throw Object.assign(new RangeError('"' + key + '" is outside of buffer bounds'), {code:"ERR_BUFFER_OUT_OF_BOUNDS"});
  }
  function fromStorage(value, byteOffset, length) {
    let bytes;
    try {
      bytes = (value instanceof ArrayBuffer ? abLength : sabLength).call(value);
    } catch { return invalidSource(value); }
    const off = +byteOffset || 0;
    if (off > bytes) outside("offset");
    if (length === undefined) return new FastBuffer(value, off);
    const count = +length || 0;
    if (count > bytes - off) outside("length");
    return new FastBuffer(value, off, Math.max(0,count));
  }
  function invalidSource(value) {
    throw Object.assign(new TypeError("The first argument must be of type string or an instance of " +
      "Buffer, ArrayBuffer, or Array or an Array-like Object. Received " + received(value)),{code:"ERR_INVALID_ARG_TYPE"});
  }
  // Keep in sync with host/bytes.rs. The caller has validated the encoding.
  function codecMode(enc) {
    return enc === "utf8" ? 0 : enc === "hex" ? 1 : enc === "base64" ? 2 :
      enc === "base64url" ? 3 : enc === "latin1" ? 4 : enc === "ascii" ? 5 : 6;
  }
  function encodeString(value, encoding, asBuffer = false) {
    const enc = typeof encoding === "string" && encoding ? requireEncoding(encoding) : "utf8";
    // Host UTF-8 decoding succeeds only on ASCII, one byte per code unit.
    const ascii = enc === "utf8";
    const decoded = host?.bufferDecode?.(value,ascii ? 0 : codecMode(enc));
    if (decoded) {
      if (!asBuffer) return decoded;
      return allocate(ascii ? value.length : viewLength.call(decoded),decoded);
    }
    // Mode 7 replaces lone surrogates. Only a non-ASCII string needs
    // another conversion and a lookup of the actual output length.
    if (ascii && host?.bufferDecode) {
      const utf8 = host.bufferDecode(value,7);
      if (utf8) return asBuffer ? allocate(viewLength.call(utf8),utf8) : utf8;
    }
    let bytes;
    if (enc === "hex") bytes = decodeHex(value);
    else if (enc === "base64" || enc === "base64url") bytes = decodeBase64(value,enc === "base64url");
    else if (enc === "utf16le") bytes = encodeUtf16le(value);
    else if (enc === "latin1" || enc === "ascii") bytes = encodeLatin1(value);
    else bytes = toUtf8Bytes(value);
    return asBuffer ? copyArray(bytes) : bytes;
  }
  // Packages such as safer-buffer copy Node's enumerable static methods.
  // Legacy callers can also construct the factories with new.
  Object.assign(Buffer, {
    from: function from(value, encodingOrOffset, length) {
      if (typeof value === "string") return encodeString(value,encodingOrOffset,true);
      if (ArrayBuffer.isView(value)) return copyArray(value);
      if (rawBuffer(value)) return fromStorage(value, encodingOrOffset, length);
      // @ref LLP 0019.003#32-binary-data — fork IPC sends the JSON
      // representation of a Buffer. Restore a fresh copy of the bytes.
      if (value && typeof value === "object") {
        const primitive = typeof value.valueOf === "function" ? value.valueOf() : value;
        if (primitive != null && primitive !== value &&
            (typeof primitive === "string" || typeof primitive === "object"))
          return Buffer.from(primitive,encodingOrOffset,length);
        let count = value.length;
        if (count === undefined && value.type === "Buffer") {
          const data = value.data;
          if (Array.isArray(data)) { value = data; count = data.length; }
        }
        if (count !== undefined || rawBuffer(value.buffer)) {
          const out = allocate(typeof count === "number" && count > 0 ? count : 0);
          for (let i = 0; i < out.length; i++) out[i] = value[i] & 0xff;
          return out;
        }
        const convert = value[Symbol.toPrimitive];
        if (typeof convert === "function") {
          const text = Reflect.apply(convert,value,["string"]);
          if (typeof text === "string") return Buffer.from(text,encodingOrOffset,length);
        }
      }
      return invalidSource(value);
    },

    copyBytesFrom: function copyBytesFrom(view,offset = 0,length) {
      if (!ArrayBuffer.isView(view) || view instanceof DataView)
        throw Object.assign(new TypeError("The view argument must be a TypedArray"),{code:"ERR_INVALID_ARG_TYPE"});
      for (const n of [offset,length === undefined ? 0 : length]) {
        if (typeof n !== "number")
          throw Object.assign(new TypeError("Expected a number"),{code:"ERR_INVALID_ARG_TYPE"});
        if (!Number.isSafeInteger(n) || n < 0)
          throw Object.assign(new RangeError("Expected a nonnegative integer"),{code:"ERR_OUT_OF_RANGE"});
      }
      const start = Math.min(offset,view.length);
      const count = Math.min(length ?? view.length,view.length-start);
      const size = view.BYTES_PER_ELEMENT;
      return Buffer.from(new Uint8Array(view.buffer,view.byteOffset+start*size,count*size));
    },

    of(...bytes) { return copyArray(bytes); },
    alloc: function alloc(size, fill, encoding) {
      const out = new FastBuffer(sizeOf(size));
      // @ref LLP 0019.003#32-binary-data — new VM storage is already zeroed.
      if (fill !== undefined && fill !== 0) out.fill(fill, 0, out.length, encoding);
      return out;
    },

    allocUnsafe: function allocUnsafe(size) { return allocate(size); },
    allocUnsafeSlow: function allocUnsafeSlow(size) { return new FastBuffer(sizeOf(size)); },
    isBuffer: function isBuffer(obj) { return obj instanceof Buffer; },
    isEncoding: function isEncoding(enc) {
      return typeof enc === "string" && !!encodingName(enc);
    },
    byteLength: function byteLength(value, encoding) {
      if (ArrayBuffer.isView(value) || rawBuffer(value)) return value.byteLength;
      if (typeof value !== "string")
        invalidType("string", "of type string or an instance of Buffer or ArrayBuffer", value);
      const n = value.length;
      if (!n) return 0;
      // Node estimates encoded length for hex and base64 even on malformed input.
      switch (normEnc(encoding)) {
        case "hex": return Math.floor(n / 2);
        case "latin1": case "ascii": return n;
        case "utf16le": return n * 2;
        case "base64": case "base64url": {
          const pad = value.endsWith("==") ? 2 : value.endsWith("=") ? 1 : 0;
          return Math.floor((n - pad) * 3 / 4);
        }
        default: return host?.bufferUtf8Length?.(value) ?? toUtf8Bytes(value).byteLength;
      }
    },
    concat: function concat(list, totalLength) {
      if (!Array.isArray(list)) invalidType("list", "an instance of Array", list);
      if (!list.length) return new FastBuffer(0);
      if (totalLength !== undefined) fillIndex("length",totalLength,bufferConstants.MAX_LENGTH);
      // @ref LLP 0019.003#32-binary-data — count the underlying views, not an
      // application-defined length. Read each list entry only once.
      const chunks = [];
      let size = 0;
      for (let i = 0, count = list.length; i < count; i++) {
        const chunk = list[i];
        if (viewTag.call(chunk) !== "Uint8Array") checkBytes(chunk,"list[" + i + "]");
        size += viewLength.call(chunk);
        chunks.push(chunk);
      }
      const len = totalLength === undefined ? size : totalLength;
      if (len > bufferConstants.MAX_LENGTH) bufferRange("length",">= 0 && <= " + bufferConstants.MAX_LENGTH,len);
      const out = allocate(len);
      let off = 0;
      for (let i = 0; i < chunks.length && off < len; i++) {
        const chunk = chunks[i];
        const count = viewLength.call(chunk);
        const n = Math.min(count, len - off);
        out.set(n === count ? chunk : Uint8Array.prototype.subarray.call(chunk,0,n), off);
        off += n;
      }
      if (off < len) out.fill(0,off);
      return out;
    },
    compare: function compare(a, b) {
      checkBytes(a, "buf1");
      checkBytes(b, "buf2");
      return compareBytes(a, 0, a.length, b, 0, b.length);
    },
  });

  class FastBuffer extends Uint8Array {
    toString(encoding, start, end) {
      const s = start === undefined ? 0 : Math.max(0, Math.trunc(+start) || 0);
      if (s >= this.length) return "";
      const e = end === undefined ? this.length : Math.min(this.length, Math.trunc(+end) || 0);
      if (e <= s) return "";
      const enc = requireEncoding(encoding);
      // @ref LLP 0019.003#32-binary-data — use the exact byte view. Keep
      // the typed codecs for shared storage and hosts without the bridge.
      if (host?.bufferEncode) {
        const result = host.bufferEncode(this,codecMode(enc),s,e);
        if (result !== undefined) return result;
      }
      const slice = s === 0 && e === this.length ? this : this.subarray(s, e);
      if (enc === "hex") return encodeHex(slice);
      if (enc === "base64") return encodeBase64(slice);
      if (enc === "base64url") return encodeBase64Url(slice);
      if (enc === "utf16le") return decodeUtf16le(slice);
      if (enc === "latin1") return decodeLatin1(slice);
      if (enc === "ascii") {
        let out = "";
        for (const b of slice) out += String.fromCharCode(b & 127);
        return out;
      }
      return _td.decode(decoderBytes(slice));
    }
    equals(other) {
      checkBytes(other,"otherBuffer");
      const len = this.length;
      if (len !== other.length) return false;
      return compareBytes(this,0,len,other,0,len) === 0;
    }
    compare(target, targetStart = 0, targetEnd, sourceStart = 0, sourceEnd = this.length) {
      checkBytes(target, "target");
      if (targetEnd === undefined) targetEnd = target.length;
      fillIndex("targetStart", targetStart, Number.MAX_SAFE_INTEGER);
      fillIndex("targetEnd", targetEnd, target.length);
      fillIndex("sourceStart", sourceStart, Number.MAX_SAFE_INTEGER);
      fillIndex("sourceEnd", sourceEnd, this.length);
      return compareBytes(this, sourceStart, sourceEnd, target, targetStart, targetEnd);
    }
    // @ref LLP 0019.003#32-binary-data — copy byte ranges even when the
    // target is a wider typed array or the views overlap in one buffer.
    copy(target, targetStart = 0, sourceStart = 0, sourceEnd = this.byteLength) {
      // Full byte copies need no additional views. The intrinsic handles
      // overlap and does its own bounds check before touching either span.
      if (sourceStart === 0 && Number.isInteger(targetStart) && targetStart >= 0 &&
          viewTag.call(this) === "Uint8Array" && viewTag.call(target) === "Uint8Array") {
        const n = viewLength.call(this);
        if (n && sourceEnd === n && n <= viewLength.call(target) - targetStart) {
          setBytes.call(target,this,targetStart);
          return n;
        }
      }
      checkView(this, "source");
      checkView(target, "target");
      const dest = copyOffset(targetStart), start = copyOffset(sourceStart), end = copyOffset(sourceEnd);
      if (dest < 0) bufferRange("targetStart", ">= 0", dest);
      if (start < 0 || start > this.byteLength) bufferRange("sourceStart", ">= 0 && <= " + this.byteLength, start);
      if (end < 0) bufferRange("sourceEnd", ">= 0", end);
      const n = Math.min(Math.min(end, this.byteLength) - start, target.byteLength - dest);
      if (n <= 0) return 0;
      const bytes = new Uint8Array(this.buffer, this.byteOffset + start, n);
      new Uint8Array(target.buffer, target.byteOffset + dest, n).set(bytes);
      return n;
    }
    fill(value, start = 0, end = this.length, encoding) {
      if (typeof value === "string") {
        if (typeof start === "string") { encoding = start; start = 0; end = this.length; }
        else if (typeof end === "string") { encoding = end; end = this.length; }
        if (encoding != null && typeof encoding !== "string") invalidType("encoding","of type string",encoding);
        if (encoding && !Buffer.isEncoding(encoding))
          throw Object.assign(new TypeError("Unknown encoding: " + encoding), {code:"ERR_UNKNOWN_ENCODING"});
      }
      fillIndex("offset", start, Number.MAX_SAFE_INTEGER);
      fillIndex("end", end, this.length);
      if (end <= start) return this;
      if (end > viewLength.call(this))
        throw Object.assign(new RangeError("Attempt to access memory outside buffer bounds"),{code:"ERR_BUFFER_OUT_OF_BOUNDS"});
      if (typeof value !== "string" && !ArrayBuffer.isView(value)) return super.fill(value, start, end);
      if (value === "") return super.fill(0, start, end);
      if (typeof value === "string" && value.length === 1) {
        const unit = value.charCodeAt(0);
        if ((unit < 128 && (!encoding || encoding === "utf8")) || encoding === "latin1" || encoding === "ascii")
          return super.fill(unit & 255,start,end);
      }
      const pattern = typeof value === "string" ? encodeString(value,encoding) : inputBytes(value);
      if (!pattern.length) throw Object.assign(new TypeError("Invalid fill value"), {code:"ERR_INVALID_ARG_VALUE"});
      // @ref LLP 0019.003#32-binary-data — seed the range once, even
      // when the pattern aliases the destination. Repeat within that view.
      if (pattern.length === 1) return super.fill(pattern[0],start,end);
      let n = Math.min(pattern.length, end - start);
      this.set(n === pattern.length ? pattern : pattern.subarray(0,n),start);
      if (start + n < end && host?.bufferRepeat?.(this,start,end,n)) return this;
      while (start + n < end) {
        const count = Math.min(n, end - start - n);
        copyWithin.call(this,start + n,start,start + count);
        n += count;
      }
      return this;
    }
    write(str, offset, length, encoding) {
      if (typeof str !== "string")
        throw Object.assign(new TypeError("argument must be a string"), {code:"ERR_INVALID_ARG_TYPE"});
      if (offset === undefined) {
        offset = 0;
        length = undefined;
        encoding = undefined;
      } else if (typeof offset === "string" && length === undefined) {
        encoding = offset;
        offset = 0;
      } else {
        fillIndex("offset",offset,this.length);
        if (typeof length === "string") {
          encoding = length;
          length = undefined;
        } else if (length !== undefined) fillIndex("length",length,this.length);
      }
      const off = offset;
      const enc = requireEncoding(encoding || "utf8");
      const bytes = encodeString(str,enc);
      const maxLen = length === undefined ? this.length - off : length;
      let n = Math.min(bytes.length, maxLen, this.length - off);
      if (n <= 0) return 0;
      if (enc === "utf16le") {
        n &= ~1;
      } else if (enc === "utf8" && n < bytes.length) {
        // Walk back past any trailing incomplete multi-byte UTF-8 sequence.
        let i = n - 1;
        while (i > 0 && (bytes[i] & 0xc0) === 0x80) i--;
        const lead = bytes[i];
        const seqLen = lead < 0x80 ? 1 : (lead & 0xe0) === 0xc0 ? 2 : (lead & 0xf0) === 0xe0 ? 3 : (lead & 0xf8) === 0xf0 ? 4 : 1;
        if (i + seqLen > n) n = i;
      }
      if (n > 0) this.set(n === bytes.length ? bytes : bytes.subarray(0,n),off);
      return n;
    }
    slice(start, end) {
      return this.subarray(start, end);
    }
    subarray(start, end) {
      // @ref LLP 0019.003#32-binary-data — Buffer slices share the same
      // storage without invoking a caller-supplied Symbol.species.
      const len = viewLength.call(this);
      const from = start === undefined ? 0 : sliceOffset(start,len);
      const to = end === undefined ? len : sliceOffset(end,len);
      return new FastBuffer(viewBuffer.call(this),viewOffset.call(this) + from,Math.max(0,to - from));
    }
    includes(val, byteOffset, encoding) {
      return findBytes(this,val,byteOffset,encoding,false) !== -1;
    }
    toJSON() { return { type: "Buffer", data: Array.from(this) }; }
    swap16() { return swapBytes(this,2); }
    swap32() { return swapBytes(this,4); }
    swap64() { return swapBytes(this,8); }
  }
  Object.setPrototypeOf(Buffer, Uint8Array);
  Buffer.prototype = FastBuffer.prototype;
  Object.defineProperty(Buffer.prototype,"constructor",{value:Buffer});
  Object.defineProperty(Buffer,Symbol.species,{get() { return FastBuffer; }});
  Object.defineProperties(Buffer.prototype,{
    parent: {enumerable:true, get() { if (this instanceof Buffer) return this.buffer; }},
    offset: {enumerable:true, get() { if (this instanceof Buffer) return this.byteOffset; }},
  });
  Buffer.poolSize = 65536;
  Object.defineProperty(Buffer.prototype,"toString",{enumerable:true});
  Buffer.prototype.toLocaleString = Buffer.prototype.toString;
  // @ref LLP 0019.003#32-binary-data — show only this view's bytes,
  // never the surrounding pool. Direct inspect() omits named properties.
  function inspect(depth, options, render) {
    const length = viewLength.call(this);
    const count = Math.min(length, inspectLimit);
    let text = "";
    for (let i = 0; i < Math.trunc(count); i++) {
      const byte = this[i];
      text += (i ? " " : "") + (byte < 16 ? "0" : "") + byte.toString(16);
    }
    if (count < length) {
      const rest = length - count;
      text += " ... " + rest + (rest === 1 ? " more byte" : " more bytes");
    }
    // Avoid enumerating a large typed array for a short preview.
    if (typeof render === "function" && length <= 10000) {
      const extras = {};
      let any = false;
      for (const key of Object.keys(this)) {
        if (/^(?:0|[1-9]\d*)$/.test(key) && Number(key) < length) continue;
        Object.defineProperty(extras,key,Object.getOwnPropertyDescriptor(this,key));
        any = true;
      }
      if (any) {
        const props = render(extras,{...options,customInspect:false});
        text += (text ? ", " : "") + props.slice(2,-2);
      }
    }
    return "<" + (this instanceof Buffer ? "Buffer" : viewTag.call(this)) + " " + text + ">";
  }
  Buffer.prototype.inspect = Buffer.prototype[Symbol.for("nodejs.util.inspect.custom")] = inspect;
  Buffer.prototype.indexOf = function indexOf(value, byteOffset, encoding) {
    return findBytes(this,value,byteOffset,encoding,false);
  };
  Buffer.prototype.lastIndexOf = function lastIndexOf(value, byteOffset, encoding) {
    return findBytes(this,value,byteOffset,encoding,true);
  };
  function sliceOffset(value,len) {
    const n = Math.trunc(+value) || 0;
    return n < 0 ? Math.max(0,len + n) : Math.min(len,n);
  }
  function swapBytes(buf,width) {
    if (buf.length % width) throw Object.assign(
      new RangeError("Buffer size must be a multiple of " + width * 8 + "-bits"),{code:"ERR_INVALID_BUFFER_SIZE"});
    if (host?.bufferSwap?.(buf,width,buf.length)) return buf;
    for (let i = 0; i < buf.length; i += width) {
      for (let a = i, b = i + width - 1; a < b; a++,b--) {
        const tmp = buf[a];
        buf[a] = buf[b];
        buf[b] = tmp;
      }
    }
    return buf;
  }
  // @ref LLP 0019.003#32-binary-data — the numeric third argument limits
  // the search, but negative offsets still count from the full view's end.
  function findBytes(buf,value,offset,encoding,reverse) {
    if (!ArrayBuffer.isView(buf))
      invalidType("buffer","an instance of Buffer, TypedArray, or DataView",buf);
    if (typeof offset === "string") {
      encoding = offset;
      offset = undefined;
    }
    const length = buf.length;
    const end = typeof encoding === "number"
      ? Math.max(0,Math.min(length,Math.trunc(encoding) || 0)) : length;
    let pos = Math.trunc(+offset);
    if (Number.isNaN(pos)) pos = reverse ? end : 0;
    if (pos < 0) pos += length;
    if (typeof value === "number") {
      if (!end || (reverse ? pos < 0 : pos >= end)) return -1;
      const start = reverse ? Math.min(end - 1,pos) : Math.max(0,pos);
      const found = host?.bufferFind?.(buf,value & 255,start,end,reverse);
      if (found !== undefined) return found;
      if (reverse) return Uint8Array.prototype.lastIndexOf.call(buf,value & 255,start);
      const at = Uint8Array.prototype.indexOf.call(buf,value & 255,start);
      return at < end ? at : -1;
    }
    const enc = typeof encoding === "string" ? encoding : undefined;
    if (typeof value === "string") value = Buffer.from(value,enc);
    else if (viewTag.call(value) !== "Uint8Array")
      invalidType("value","one of type number or string or an instance of Buffer or Uint8Array",value);
    const size = viewLength.call(value);
    if (!size) return Math.max(0,Math.min(pos,end));
    if (size > end || (reverse ? pos < 0 : pos + size > end)) return -1;
    const stride = normEnc(enc) === "utf16le" ? 2 : 1;
    const n = size - size % stride;
    if (!n) return -1;
    const limit = end - n;
    const start = reverse ? Math.min(pos,limit) : Math.max(0,pos);
    const first = start - start % stride;
    if (host?.bufferFind && stride === 1 && end >= 32) {
      const at = host.bufferFind(buf,value,first,end,reverse);
      if (at !== undefined) return at;
    }
    if (n >= 32) return findLong(buf,value,n,first,end,stride,reverse);
    const step = reverse ? -stride : stride;
    outer: for (let i = first; i >= 0 && i <= limit; i += step) {
      for (let j = 0; j < n; j++) if (buf[i+j] !== value[j]) continue outer;
      return i;
    }
    return -1;
  }
  // Knuth-Morris-Pratt keeps repeated prefixes linear. Read both inputs
  // backwards for lastIndexOf without allocating reversed copies.
  function findLong(buf,needle,n,first,end,stride,reverse) {
    const step = reverse ? -1 : 1;
    const base = reverse ? n - 1 : 0;
    const prefix = new Uint32Array(n);
    for (let i = 1, j = 0; i < n; i++) {
      const c = needle[base + i * step];
      while (j && c !== needle[base + j * step]) j = prefix[j-1];
      if (c === needle[base + j * step]) j++;
      prefix[i] = j;
    }
    for (let i = first + base, j = 0; i >= 0 && i < end; i += step) {
      const c = buf[i];
      while (j && c !== needle[base + j * step]) j = prefix[j-1];
      if (c === needle[base + j * step]) j++;
      if (j === n) {
        const at = reverse ? i : i - n + 1;
        if (at % stride === 0) return at;
        j = prefix[j-1];
      }
    }
    return -1;
  }
  const typedArray = Object.getPrototypeOf(Uint8Array.prototype);
  const {copyWithin} = typedArray;
  const setBytes = Uint8Array.prototype.set;
  const viewTag = Object.getOwnPropertyDescriptor(typedArray,Symbol.toStringTag).get;
  const viewLength = Object.getOwnPropertyDescriptor(typedArray,"length").get;
  const viewBuffer = Object.getOwnPropertyDescriptor(typedArray,"buffer").get;
  const viewOffset = Object.getOwnPropertyDescriptor(typedArray,"byteOffset").get;
  // @ref LLP 0019.003#32-binary-data — the decoder borrows ordinary
  // bytes. Copy just this view with atomic reads for shared storage.
  function decoderBytes(view) {
    return SharedArrayBuffer && viewBuffer.call(view) instanceof SharedArrayBuffer
      ? new Uint8Array(view) : view;
  }
  function received(value) {
    const type = typeof value;
    if (value == null) return String(value);
    if (type === "function") return "function " + value.name;
    if (type === "object") return value.constructor?.name ? "an instance of " + value.constructor.name :
      globalThis.__ibex_node_modules?.["node:util"]?.inspect(value,{depth:-1}) ?? "[Object]";
    const text = type === "string" ? "'" + value + "'" : String(value) + (type === "bigint" ? "n" : "");
    return "type " + type + " (" + text + ")";
  }
  function invalidType(name, expected, value) {
    throw Object.assign(new TypeError('The "' + name + '" argument must be ' + expected +
      '. Received ' + received(value)), {code:"ERR_INVALID_ARG_TYPE"});
  }
  function checkBytes(value, name) {
    if (viewTag.call(value) === "Uint8Array") return;
    invalidType(name,"an instance of Buffer or Uint8Array",value);
  }
  // @ref LLP 0019.003#32-binary-data — a reversed range contributes zero bytes.
  function compareBytes(a, start, end, b, other, limit) {
    if (host?.bufferCompare) {
      const result = host.bufferCompare(a,start,end,b,other,limit);
      if (result !== undefined) return result;
    }
    const left = Math.max(0, end - start), right = Math.max(0, limit - other);
    const n = Math.min(left, right);
    for (let i = 0; i < n; i++) {
      const x = a[start + i], y = b[other + i];
      if (x !== y) return x < y ? -1 : 1;
    }
    return left === right ? 0 : left < right ? -1 : 1;
  }
  function checkView(value, name) {
    if (!ArrayBuffer.isView(value)) invalidType(name,"an instance of Buffer or Uint8Array",value);
  }
  function copyOffset(value) {
    const n = +value;
    return Number.isFinite(n) ? Math.floor(n) : 0;
  }
  function fillIndex(name, value, limit) {
    if (typeof value !== "number") invalidType(name,"of type number",value);
    if (!Number.isInteger(value)) bufferRange(name, "an integer", value);
    if (value < 0 || value > limit) bufferRange(name, ">= 0 && <= " + limit, value);
  }
  for (const encoding of ["latin1", "utf8", "ascii", "ucs2", "hex", "base64", "base64url"]) {
    Buffer.prototype[encoding + "Write"] = function(text, offset = 0, length = this.length - offset) {
      if (offset < 0 || offset > this.length || length < 0 || length > this.length - offset)
        throw Object.assign(new RangeError("Attempt to access memory outside buffer bounds"),{code:"ERR_BUFFER_OUT_OF_BOUNDS"});
      return this.write(text,offset,length,encoding);
    };
    Buffer.prototype[encoding + "Slice"] = function(start = 0, end = this.length) {
      start = Math.trunc(+start) || 0;
      end = Math.trunc(+end) || 0;
      if (start < 0 || end < 0 || (end > start && end > this.length))
        throw Object.assign(new RangeError("Index out of range"), {code:"ERR_OUT_OF_RANGE"});
      return start >= end ? "" : this.toString(encoding, start, end);
    };
  }
  // @ref LLP 0019.003#32-binary-data — keep the view's bounds, including for sliced Buffers.
  function bufferRange(key, range, value) {
    let text = String(value);
    if ((typeof value === "bigint" || Number.isInteger(value)) && (value > 4294967296 || value < -4294967296))
      text = text.replace(/\B(?=(\d{3})+(?!\d))/g, "_");
    if (typeof value === "bigint") text += "n";
    const err = new RangeError('The value of "' + key + '" is out of range. It must be ' + range + '. Received ' + text);
    throw Object.assign(err, {code:"ERR_OUT_OF_RANGE"});
  }
  function bufferIndex(key, n, low, high) {
    if (typeof n !== "number")
      throw Object.assign(new TypeError('The "' + key + '" argument must be of type number'), {code:"ERR_INVALID_ARG_TYPE"});
    if (!Number.isInteger(n) && (Number.isNaN(n) || Number.isFinite(n))) bufferRange(key, "an integer", n);
    if (high < 0)
      throw Object.assign(new RangeError("Attempt to access memory outside buffer bounds"), {code:"ERR_BUFFER_OUT_OF_BOUNDS"});
    if (n < low || n > high) bufferRange(key, ">= " + low + " and <= " + high, n);
  }
  function bufferMethods(name, read, write) {
    Buffer.prototype["read" + name] = read;
    Buffer.prototype["write" + name] = write;
    if (name.includes("UInt")) {
      const alias = name.replace("UInt", "Uint");
      Buffer.prototype["read" + alias] = read;
      Buffer.prototype["write" + alias] = write;
    }
  }
  function integerMethods(width, signed, le) {
    const name = (signed ? "Int" : "UInt") + (width ? width * 8 : "") + (width === 1 ? "" : le ? "LE" : "BE");
    const limit = 2 ** (8 * width - (signed ? 1 : 0));
    bufferMethods(name, function(offset, size) {
      const n = width || size;
      if (width && offset === undefined) offset = 0;
      if (!width) bufferIndex("byteLength", n, 1, 6);
      bufferIndex("offset", offset, 0, this.length - n);
      // Bitwise operations keep the low 32 bits. Wider fields need arithmetic.
      if (n === 1) return signed ? this[offset] << 24 >> 24 : this[offset];
      if (n === 2) {
        const x = le ? this[offset] | this[offset+1] << 8 : this[offset] << 8 | this[offset+1];
        return signed ? x << 16 >> 16 : x;
      }
      if (n === 4) {
        const x = le ? this[offset] | this[offset+1] << 8 | this[offset+2] << 16 | this[offset+3] << 24
          : this[offset] << 24 | this[offset+1] << 16 | this[offset+2] << 8 | this[offset+3];
        return signed ? x : x >>> 0;
      }
      let x = 0;
      for (let i = 0; i < n; i++) x = x * 256 + this[offset + (le ? n - i - 1 : i)];
      return signed && x >= 2 ** (8 * n - 1) ? x - 2 ** (8 * n) : x;
    }, function(value, offset, size) {
      const n = width || size;
      if (width && offset === undefined) offset = 0;
      if (!width) bufferIndex("byteLength", n, 1, 6);
      bufferIndex("offset", offset, 0, this.length - n);
      const bits = 8 * n - (signed ? 1 : 0);
      const high = width ? limit : 2 ** bits, low = signed ? -high : 0;
      let x = +value;
      if (x < low || x > high - 1) {
        const range = n <= 4 ? ">= " + low + " and <= " + (high - 1)
          : (signed ? ">= -(2 ** " + bits + ")" : ">= 0") + " and < 2 ** " + bits;
        bufferRange("value", range, x);
      }
      if (n <= 4) {
        let pos = le ? offset : offset + n - 1;
        const step = le ? 1 : -1;
        this[pos] = x & 255;
        if (n >= 2) this[pos += step] = x >>> 8 & 255;
        if (n >= 3) this[pos += step] = x >>> 16 & 255;
        if (n === 4) this[pos + step] = x >>> 24;
        return offset + n;
      }
      x = Math.trunc(x);
      for (let i = 0; i < n; i++) {
        this[offset + (le ? i : n - 1 - i)] = x & 255;
        x = Math.floor(x / 256);
      }
      return offset + n;
    });
  }
  function viewMethods(name, type, n, le) {
    const get = "get" + type, set = "set" + type;
    const big = name.startsWith("Big");
    function view(buf) {
      return new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    }
    bufferMethods(name + (le ? "LE" : "BE"), function(offset = 0) {
      bufferIndex("offset", offset, 0, this.length - n);
      if (!big) {
        const value = host?.bufferFloat?.(this,offset,n,le);
        if (value !== undefined) return value;
      }
      return view(this)[get](offset, le);
    }, function(value, offset = 0) {
      if (big) {
        if (typeof value !== "bigint") throw new TypeError("Expected a BigInt");
        if (name === "BigInt64" && (value < -9223372036854775808n || value > 9223372036854775807n))
          bufferRange("value", ">= -(2n ** 63n) and < 2n ** 63n", value);
        if (name === "BigUInt64" && (value < 0n || value > 18446744073709551615n))
          bufferRange("value", ">= 0n and < 2n ** 64n", value);
      }
      bufferIndex("offset", offset, 0, this.length - n);
      if (big || !host?.bufferFloat?.(this,offset,n,le,value)) view(this)[set](offset,value,le);
      return offset + n;
    });
  }
  for (const le of [false, true]) {
    for (const signed of [false, true]) {
      if (!le) integerMethods(1, signed, le);
      for (const width of [2, 4, 0]) integerMethods(width, signed, le);
    }
    viewMethods("Float", "Float32", 4, le);
    viewMethods("Double", "Float64", 8, le);
    viewMethods("BigInt64", "BigInt64", 8, le);
    viewMethods("BigUInt64", "BigUint64", 8, le);
  }
  const _tdFatal = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  // @ref LLP 0019.003#32-binary-data — Node uses strict conversions
  // between UTF encodings and substitutes '?' for unrepresentable scalars
  // in single-byte destinations. This differs from Buffer's byte masking.
  function conversionError(code,errno) {
    throw Object.assign(new Error("Unable to transcode Buffer [" + code + "]"),{code,errno});
  }
  function textEncoding(name) {
    const enc = name == null || name === "" ? "utf8" : encodingName(name);
    if (enc === "utf8" || enc === "utf16le" || enc === "ascii" || enc === "latin1") return enc;
    conversionError("U_ILLEGAL_ARGUMENT_ERROR",1);
  }
  function transcode(source, fromEncoding, toEncoding) {
    checkBytes(source,"source");
    const n = viewLength.call(source);
    if (!n) return new FastBuffer(0);
    const from = textEncoding(fromEncoding), to = textEncoding(toEncoding);
    let text;
    if (from === "utf8") {
      try { text = (to === "utf16le" ? _tdFatal : _td).decode(decoderBytes(source)); }
      catch { conversionError("U_INVALID_CHAR_FOUND",10); }
    } else if (from === "utf16le") {
      text = decodeUtf16le(source);
      if (to === "utf8" && (!text.length || !text.isWellFormed()))
        conversionError("U_INVALID_CHAR_FOUND",10);
      if (to === "utf16le") {
        const last = text.charCodeAt(text.length-1);
        if ((n & 1) && !(last >= 0xd800 && last <= 0xdbff)) text += "\ufffd";
        text = text.toWellFormed();
      }
    } else {
      text = decodeLatin1(source);
      if (from === "ascii" && to !== "utf16le") text = text.replace(/[\x80-\xff]/g,"\ufffd");
    }
    let bytes;
    if (to === "utf8") bytes = toUtf8Bytes(text);
    else if (to === "utf16le") bytes = encodeUtf16le(text);
    else {
      if (text.charCodeAt(0) === 0xfeff) text = text.slice(1);
      bytes = encodeLatin1(text.replace(to === "ascii" ? /[^\x00-\x7f]/gu : /[^\x00-\xff]/gu,"?"));
    }
    return new FastBuffer(bytes.buffer,bytes.byteOffset,bytes.byteLength);
  }
  function inputBytes(input) {
    const view = ArrayBuffer.isView(input);
    if (!view && !rawBuffer(input)) throw Object.assign(
      new TypeError('The "input" argument must be an instance of ArrayBuffer or ArrayBufferView.'),
      {code:"ERR_INVALID_ARG_TYPE"});
    const raw = view ? input.buffer : input;
    if (raw.detached) throw Object.assign(new Error("Cannot validate a detached buffer"), {code:"ERR_INVALID_STATE"});
    return view ? new Uint8Array(raw, input.byteOffset, input.byteLength) : new Uint8Array(raw);
  }
  function isUtf8(input) {
    const valid = host?.bufferValid?.(input,false);
    if (valid !== undefined) return valid;
    const bytes = inputBytes(input);
    try { _tdFatal.decode(decoderBytes(bytes)); return true; } catch { return false; }
  }
  function isAscii(input) {
    const valid = host?.bufferValid?.(input,true);
    if (valid !== undefined) return valid;
    const bytes = inputBytes(input);
    for (let i = 0; i < bytes.length; i++) if (bytes[i] > 0x7f) return false;
    return true;
  }
  const bufferConstants = Object.freeze({ MAX_LENGTH: Number.MAX_SAFE_INTEGER, MAX_STRING_LENGTH: 0x1fffffe8 });
  let inspectLimit = 50;
  const bufferMod = {
    Buffer, isUtf8, isAscii, atob, btoa, transcode,
    kMaxLength: bufferConstants.MAX_LENGTH,
    kStringMaxLength: bufferConstants.MAX_STRING_LENGTH,
    get INSPECT_MAX_BYTES() { return inspectLimit; },
    set INSPECT_MAX_BYTES(n) {
      if (typeof n !== "number") invalidType("size","of type number",n);
      if (!(n >= 0)) bufferRange("size",">= 0",n);
      inspectLimit = n;
    },
    Blob: globalThis.Blob, File: globalThis.File,
  };
  Object.defineProperty(bufferMod,"constants",{value:bufferConstants,enumerable:true});
  return { bufferMod, normEnc, toUtf8Bytes, encodeString, attach };
}
