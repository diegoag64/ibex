// @ref LLP 0019.003#3-built-in-identity-and-discovery — one Buffer class for globals, streams and node:buffer.
export function init() {
  // @ref LLP 0019.003#63-script-contexts — keep the private codec usable
  // after a context replaces its public typed array constructors.
  const {Array,ArrayBuffer,DataView,Math,Number,Object,SharedArrayBuffer,String,Symbol,Uint8Array} = globalThis;
  const _te = new TextEncoder();
  const _td = new TextDecoder("utf-8", { ignoreBOM: true });

  function toUtf8Bytes(str) { return _te.encode(String(str)); }

  function encodeHex(bytes) {
    let out = "";
    for (let i = 0; i < bytes.length; i++) {
      const b = bytes[i];
      out += (b < 16 ? "0" : "") + b.toString(16);
    }
    return out;
  }

  function decodeHex(str) {
    const clean = String(str);
    const len = clean.length >> 1;
    const out = new Uint8Array(len);
    for (let i = 0; i < len; i++) {
      const v = parseInt(clean.slice(i * 2, i * 2 + 2), 16);
      if (Number.isNaN(v)) return out.subarray(0, i);
      out[i] = v;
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
    let bin = "";
    for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin);
  }

  function encodeBase64Url(bytes) {
    return encodeBase64(bytes).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }

  function decodeBase64(str) {
    const s = String(str);
    const out = new Uint8Array(Math.floor((s.length * 3) / 4));
    let outLen = 0;
    let buf = 0;
    let count = 0;
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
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

  function normEnc(enc) {
    if (!enc) return "utf8";
    const e = String(enc).toLowerCase();
    if (e === "utf8" || e === "utf-8") return "utf8";
    if (e === "utf16le" || e === "utf-16le" || e === "ucs2" || e === "ucs-2") return "utf16le";
    if (e === "latin1" || e === "binary") return "latin1";
    if (e === "ascii") return "ascii";
    if (e === "hex") return "hex";
    if (e === "base64") return "base64";
    if (e === "base64url") return "base64url";
    return "utf8";
  }

  function rawBuffer(value) {
    return value instanceof ArrayBuffer ||
      (typeof SharedArrayBuffer !== "undefined" && value instanceof SharedArrayBuffer);
  }

  class Buffer extends Uint8Array {
    static from(value, encodingOrOffset, length) {
      if (typeof value === "string") {
        const enc = normEnc(encodingOrOffset);
        if (enc === "hex") return new Buffer(decodeHex(value));
        if (enc === "base64" || enc === "base64url") return new Buffer(decodeBase64(value));
        if (enc === "utf16le") return new Buffer(encodeUtf16le(value));
        if (enc === "latin1" || enc === "ascii") return new Buffer(encodeLatin1(value));
        return new Buffer(toUtf8Bytes(value));
      }
      if (rawBuffer(value)) {
        const off = encodingOrOffset || 0;
        const len = length === undefined ? value.byteLength - off : length;
        return new Buffer(value, off, len);
      }
      if (ArrayBuffer.isView(value)) {
        const out = new Buffer(value.length ?? 0);
        if (out.length) out.set(value);
        return out;
      }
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
          const out = new Buffer(typeof count === "number" && count > 0 ? count : 0);
          for (let i = 0; i < out.length; i++) out[i] = value[i] & 0xff;
          return out;
        }
        const convert = value[Symbol.toPrimitive];
        if (typeof convert === "function") {
          const text = Reflect.apply(convert,value,["string"]);
          if (typeof text === "string") return Buffer.from(text,encodingOrOffset,length);
        }
      }
      const type = typeof value;
      const received = value == null ? String(value) : type === "function" ? "function " + value.name :
        type === "object" ? (value.constructor?.name ? "an instance of " + value.constructor.name :
          globalThis.__ibex_node_modules?.["node:util"]?.inspect(value,{depth:-1}) ?? "[Object]") :
        "type " + type + " (" + String(value) + (type === "bigint" ? "n" : "") + ")";
      throw Object.assign(new TypeError("The first argument must be of type string or an instance of " +
        "Buffer, ArrayBuffer, or Array or an Array-like Object. Received " + received),{code:"ERR_INVALID_ARG_TYPE"});
    }

    static copyBytesFrom(view,offset = 0,length) {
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
    }

    static alloc(size, fill, encoding) {
      const out = new Buffer(size | 0);
      if (fill !== undefined) out.fill(fill, 0, out.length, encoding);
      return out;
    }

    static allocUnsafe(size) { return new Buffer(size | 0); }
    static allocUnsafeSlow(size) {
      if (typeof size !== "number") throw Object.assign(new TypeError('The "size" argument must be of type number'),
        {code:"ERR_INVALID_ARG_TYPE"});
      if (size < 0 || size > Number.MAX_SAFE_INTEGER)
        throw Object.assign(new RangeError('The value of "size" is out of range'),{code:"ERR_OUT_OF_RANGE"});
      return new Buffer(size);
    }
    static isBuffer(obj) { return obj instanceof Buffer; }
    static isEncoding(enc) {
      if (typeof enc !== "string") return false;
      const e = enc.toLowerCase();
      return (
        e === "utf8" || e === "utf-8" ||
        e === "utf16le" || e === "utf-16le" || e === "ucs2" || e === "ucs-2" ||
        e === "hex" || e === "base64" || e === "base64url" ||
        e === "latin1" || e === "binary" || e === "ascii"
      );
    }
    static byteLength(value, encoding) {
      if (typeof value === "string") return Buffer.from(value, encoding).byteLength;
      if (ArrayBuffer.isView(value) || rawBuffer(value)) return value.byteLength;
      return 0;
    }
    static concat(list, totalLength) {
      let len = totalLength;
      if (len === undefined) {
        len = 0;
        for (let i = 0; i < list.length; i++) len += list[i].length;
      }
      const out = new Buffer(len);
      let off = 0;
      for (let i = 0; i < list.length && off < len; i++) {
        const chunk = list[i];
        const n = Math.min(chunk.length, len - off);
        out.set(n === chunk.length ? chunk : chunk.subarray(0, n), off);
        off += n;
      }
      return out;
    }
    static compare(a, b) {
      checkBytes(a, "buf1");
      checkBytes(b, "buf2");
      return compareBytes(a, 0, a.length, b, 0, b.length);
    }

    toString(encoding, start, end) {
      const s = start === undefined ? 0 : start;
      const e = end === undefined ? this.length : end;
      const slice = s === 0 && e === this.length ? this : this.subarray(s, e);
      const enc = normEnc(encoding);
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
      return _td.decode(slice);
    }
    equals(other) { return Buffer.compare(this, other) === 0; }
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
        if (encoding && !Buffer.isEncoding(encoding))
          throw Object.assign(new TypeError("Unknown encoding: " + encoding), {code:"ERR_UNKNOWN_ENCODING"});
      }
      fillIndex("offset", start, Number.MAX_SAFE_INTEGER);
      fillIndex("end", end, this.length);
      if (end <= start) return this;
      if (typeof value !== "string" && !ArrayBuffer.isView(value)) return super.fill(value, start, end);
      if (value === "") return super.fill(0, start, end);
      const pattern = Buffer.from(value, encoding);
      if (!pattern.length) throw Object.assign(new TypeError("Invalid fill value"), {code:"ERR_INVALID_ARG_VALUE"});
      let n = Math.min(pattern.length, end - start);
      this.set(pattern.subarray(0, n), start);
      while (start + n < end) {
        const count = Math.min(n, end - start - n);
        this.set(new Uint8Array(this.buffer, this.byteOffset + start, count), start + n);
        n += count;
      }
      return this;
    }
    write(str, offset, length, encoding) {
      if (typeof offset === "string") {
        encoding = offset;
        offset = 0;
        length = undefined;
      } else if (typeof length === "string") {
        encoding = length;
        length = undefined;
      }
      const off = offset === undefined ? 0 : offset;
      const enc = normEnc(encoding);
      const bytes = Buffer.from(str, enc);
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
      if (n > 0) this.set(bytes.subarray(0, n), off);
      return n;
    }
    slice(start, end) {
      const sub = super.subarray(start, end);
      return new Buffer(sub.buffer, sub.byteOffset, sub.byteLength);
    }
    subarray(start, end) {
      const sub = super.subarray(start, end);
      return new Buffer(sub.buffer, sub.byteOffset, sub.byteLength);
    }
    indexOf(val, byteOffset, encoding) {
      if (typeof byteOffset === "string") {
        encoding = byteOffset;
        byteOffset = 0;
      }
      const rawOff = byteOffset === undefined ? 0 : byteOffset;
      const off = rawOff < 0 ? Math.max(0, this.length + rawOff) : rawOff;
      if (typeof val === "number") return super.indexOf(val & 0xff, off);
      const needle = typeof val === "string" ? Buffer.from(val, encoding) : Buffer.from(val);
      if (needle.length === 0) return off <= this.length ? off : this.length;
      const limit = this.length - needle.length;
      outer: for (let i = off; i <= limit; i++) {
        for (let j = 0; j < needle.length; j++) {
          if (this[i + j] !== needle[j]) continue outer;
        }
        return i;
      }
      return -1;
    }
    includes(val, byteOffset, encoding) {
      return this.indexOf(val, byteOffset, encoding) !== -1;
    }
    toJSON() { return { type: "Buffer", data: Array.from(this) }; }
  }
  const viewTag = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype),Symbol.toStringTag).get;
  function checkBytes(value, name) {
    if (viewTag.call(value) === "Uint8Array") return;
    const received = value == null ? String(value)
      : typeof value === "object" ? "an instance of " + (value.constructor?.name || "Object")
      : "type " + typeof value + " (" + (typeof value === "string" ? "'" + value + "'" : String(value)) + ")";
    throw Object.assign(new TypeError('The "' + name +
      '" argument must be an instance of Buffer or Uint8Array. Received ' + received), {code:"ERR_INVALID_ARG_TYPE"});
  }
  // @ref LLP 0019.003#32-binary-data — a reversed range contributes zero bytes.
  function compareBytes(a, start, end, b, other, limit) {
    const left = Math.max(0, end - start), right = Math.max(0, limit - other);
    const n = Math.min(left, right);
    for (let i = 0; i < n; i++) {
      const x = a[start + i], y = b[other + i];
      if (x !== y) return x < y ? -1 : 1;
    }
    return left === right ? 0 : left < right ? -1 : 1;
  }
  function checkView(value, name) {
    if (!ArrayBuffer.isView(value)) {
      const error = new TypeError('The "' + name + '" argument must be an instance of Buffer or Uint8Array');
      throw Object.assign(error, {code:"ERR_INVALID_ARG_TYPE"});
    }
  }
  function copyOffset(value) {
    const n = +value;
    return Number.isFinite(n) ? Math.floor(n) : 0;
  }
  function fillIndex(name, value, limit) {
    if (typeof value !== "number") throw Object.assign(
      new TypeError('The "' + name + '" argument must be of type number'), {code:"ERR_INVALID_ARG_TYPE"});
    if (!Number.isInteger(value)) bufferRange(name, "an integer", value);
    if (value < 0 || value > limit) bufferRange(name, ">= 0 && <= " + limit, value);
  }
  for (const encoding of ["latin1", "utf8", "ascii", "ucs2", "hex", "base64", "base64url"]) {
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
    if (Number.isNaN(n) || (Number.isFinite(n) && !Number.isInteger(n))) bufferRange(key, "an integer", n);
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
    function check(buf, offset, n) {
      if (!width) bufferIndex("byteLength", n, 1, 6);
      bufferIndex("offset", offset, 0, buf.length - n);
    }
    bufferMethods(name, function(offset, size) {
      const n = width || size;
      if (width && offset === undefined) offset = 0;
      check(this, offset, n);
      let x = 0;
      for (let i = 0; i < n; i++) x = x * 256 + this[offset + (le ? n - i - 1 : i)];
      return signed && x >= 2 ** (8 * n - 1) ? x - 2 ** (8 * n) : x;
    }, function(value, offset, size) {
      const n = width || size;
      if (width && offset === undefined) offset = 0;
      check(this, offset, n);
      const bits = 8 * n - (signed ? 1 : 0);
      const high = 2 ** bits, low = signed ? -high : 0;
      let x = +value;
      if (x < low || x > high - 1) {
        const range = n <= 4 ? ">= " + low + " and <= " + (high - 1)
          : (signed ? ">= -(2 ** " + bits + ")" : ">= 0") + " and < 2 ** " + bits;
        bufferRange("value", range, x);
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
    function view(buf, offset) {
      bufferIndex("offset", offset, 0, buf.length - n);
      return new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    }
    bufferMethods(name + (le ? "LE" : "BE"), function(offset = 0) {
      return view(this, offset)["get" + type](offset, le);
    }, function(value, offset = 0) {
      if (name.startsWith("Big")) {
        if (typeof value !== "bigint") throw new TypeError("Expected a BigInt");
        if (name === "BigInt64" && (value < -9223372036854775808n || value > 9223372036854775807n))
          bufferRange("value", ">= -(2n ** 63n) and < 2n ** 63n", value);
        if (name === "BigUInt64" && (value < 0n || value > 18446744073709551615n))
          bufferRange("value", ">= 0n and < 2n ** 64n", value);
      }
      view(this, offset)["set" + type](offset, value, le);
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
  // Packages such as safer-buffer copy Node's enumerable static methods.
  for (const key of ["from", "copyBytesFrom", "alloc", "allocUnsafe", "allocUnsafeSlow", "isBuffer", "compare", "isEncoding", "concat", "byteLength"]) {
    Object.defineProperty(Buffer, key, { enumerable: true });
  }

  const _tdFatal = new TextDecoder("utf-8", { fatal: true });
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
    const bytes = inputBytes(input);
    try { _tdFatal.decode(bytes); return true; } catch { return false; }
  }
  function isAscii(input) {
    const bytes = inputBytes(input);
    for (let i = 0; i < bytes.length; i++) if (bytes[i] > 0x7f) return false;
    return true;
  }
  const bufferConstants = { MAX_LENGTH: 0x7fffffff, MAX_STRING_LENGTH: 0x1fffffe8 };
  const bufferMod = {
    Buffer, isUtf8, isAscii, atob, btoa,
    kMaxLength: bufferConstants.MAX_LENGTH,
    constants: bufferConstants,
    get Blob() { return globalThis.Blob; },
    get File() { return globalThis.File; },
  };
  return { bufferMod, normEnc, toUtf8Bytes };
}
