// Core Tier 1 CLI shim: Buffer, EventEmitter, Stream, process (with live incremental stdin +
// real timers + ref/unref), and runtime event dispatcher (`LLP 0019`).

export function init(host, standalone) {
  const _te = new TextEncoder();
  const _td = new TextDecoder();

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
      if (value instanceof ArrayBuffer) {
        const off = encodingOrOffset || 0;
        const len = length === undefined ? value.byteLength - off : length;
        return new Buffer(value, off, len);
      }
      if (ArrayBuffer.isView(value)) {
        const view = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
        const out = new Buffer(view.length);
        out.set(view);
        return out;
      }
      if (Array.isArray(value)) {
        const out = new Buffer(value.length);
        for (let i = 0; i < value.length; i++) out[i] = value[i] & 0xff;
        return out;
      }
      throw new TypeError("Buffer.from: unsupported argument type");
    }

    static alloc(size, fill, encoding) {
      const out = new Buffer(size | 0);
      if (fill !== undefined) {
        if (typeof fill === "number") {
          out.fill(fill & 0xff);
        } else {
          const f = typeof fill === "string" ? Buffer.from(fill, encoding) : Buffer.from(fill);
          if (f.length > 0) {
            for (let i = 0; i < out.length; i++) out[i] = f[i % f.length];
          }
        }
      }
      return out;
    }

    static allocUnsafe(size) { return new Buffer(size | 0); }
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
      if (ArrayBuffer.isView(value) || value instanceof ArrayBuffer) return value.byteLength;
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
      const n = Math.min(a.length, b.length);
      for (let i = 0; i < n; i++) if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1;
      return a.length === b.length ? 0 : a.length < b.length ? -1 : 1;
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
      if (enc === "latin1" || enc === "ascii") return decodeLatin1(slice);
      return _td.decode(slice);
    }
    equals(other) { return Buffer.compare(this, other) === 0; }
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
  for (const key of ["from", "alloc", "allocUnsafe", "isBuffer", "compare", "isEncoding", "concat", "byteLength"]) {
    Object.defineProperty(Buffer, key, { enumerable: true });
  }

  const _tdFatal = new TextDecoder("utf-8", { fatal: true });
  function isUtf8(input) {
    let bytes;
    if (input instanceof ArrayBuffer) bytes = new Uint8Array(input);
    else if (ArrayBuffer.isView(input)) bytes = new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
    else throw new TypeError("The \"input\" argument must be an instance of ArrayBuffer or ArrayBufferView.");
    try { _tdFatal.decode(bytes); return true; } catch { return false; }
  }
  function isAscii(input) {
    let bytes;
    if (input instanceof ArrayBuffer) bytes = new Uint8Array(input);
    else if (ArrayBuffer.isView(input)) bytes = new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
    else throw new TypeError("The \"input\" argument must be an instance of ArrayBuffer or ArrayBufferView.");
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

  function initEmitter(target) {
    target._events = Object.create(null);
    target._maxListeners = undefined;
  }
  class EventEmitter {
    constructor() { initEmitter(this); }
    setMaxListeners(n) { this._maxListeners = n; return this; }
    getMaxListeners() { return this._maxListeners ?? EventEmitter.defaultMaxListeners; }
    on(type, fn) {
      if (typeof fn !== "function") throw new TypeError("listener must be a function");
      if (!this._events) initEmitter(this);
      (this._events[type] ||= []).push(fn);
      return this;
    }
    addListener(type, fn) { return this.on(type, fn); }
    prependListener(type, fn) {
      if (typeof fn !== "function") throw new TypeError("listener must be a function");
      if (!this._events) initEmitter(this);
      (this._events[type] ||= []).unshift(fn);
      return this;
    }
    once(type, fn) {
      if (typeof fn !== "function") throw new TypeError("listener must be a function");
      const wrap = (...args) => { this.off(type, wrap); fn.apply(this, args); };
      wrap._orig = fn;
      return this.on(type, wrap);
    }
    prependOnceListener(type, fn) {
      if (typeof fn !== "function") throw new TypeError("listener must be a function");
      const wrap = (...args) => { this.off(type, wrap); fn.apply(this, args); };
      wrap._orig = fn;
      return this.prependListener(type, wrap);
    }
    off(type, fn) {
      const list = this._events?.[type];
      if (!list) return this;
      const idx = list.findIndex((f) => f === fn || f._orig === fn);
      if (idx !== -1) list.splice(idx, 1);
      if (list.length === 0) delete this._events[type];
      return this;
    }
    removeListener(type, fn) { return this.off(type, fn); }
    removeAllListeners(type) {
      if (type === undefined) this._events = Object.create(null);
      else if (this._events) delete this._events[type];
      return this;
    }
    listeners(type) { return (this._events?.[type] || []).map((f) => f._orig || f); }
    rawListeners(type) { return (this._events?.[type] || []).slice(); }
    listenerCount(type, listener) {
      const list = this._events?.[type];
      if (!list) return 0;
      if (typeof listener !== "function") return list.length;
      return list.filter(fn => fn === listener || fn._orig === listener).length;
    }
    eventNames() { return Object.keys(this._events || {}); }
    emit(type, ...args) {
      const list = this._events?.[type];
      if (!list || list.length === 0) {
        if (type === "error") {
          const err = args[0] instanceof Error ? args[0] : new Error(String(args[0] || "Unhandled error"));
          throw err;
        }
        return false;
      }
      for (const fn of list.slice()) fn.apply(this, args);
      return true;
    }
  }
  EventEmitter.defaultMaxListeners = 10;
  let objectWaterMark = 16, byteWaterMark = 65536;
  function getDefaultHighWaterMark(objectMode) { return objectMode ? objectWaterMark : byteWaterMark; }
  function setDefaultHighWaterMark(objectMode, value) {
    if (typeof value !== "number")
      throw Object.assign(new TypeError("Expected a number"), {code:"ERR_INVALID_ARG_TYPE"});
    if (!Number.isSafeInteger(value) || value < 0)
      throw Object.assign(new RangeError("Invalid high water mark"), {code:"ERR_OUT_OF_RANGE"});
    if (objectMode) objectWaterMark = value;
    else byteWaterMark = value;
  }
  function waterMark(stream, options, side, objectMode) {
    const key = stream instanceof Duplex && options.highWaterMark == null ? side + "HighWaterMark" : "highWaterMark";
    const n = options[key] ?? getDefaultHighWaterMark(objectMode);
    if (!Number.isInteger(n) || n < 0)
      throw Object.assign(new TypeError("The property 'options." + key + "' is invalid. Received " +
        modules["node:util"].inspect(n)), {code:"ERR_INVALID_ARG_VALUE"});
    return n;
  }
  class Stream extends EventEmitter { static Stream = Stream; }
  // @ref LLP 0019.003#51-duplex-tcp — expose live queue state to older stream consumers.
  function writableState(s) {
    return s._writeView ??= {
      get length() { return s.writableLength; },
      get highWaterMark() { return s.writableHighWaterMark; },
      get finished() { return s.writableFinished; },
      get needDrain() { return s.writableNeedDrain; },
      get errorEmitted() { return !!s._writeErrorEmitted; },
    };
  }
  function initReadable(s, options = {}) {
    s._encoding = null;
    s._ended = s._paused = s.destroyed = s.closed = false;
    s._readAutoDestroy = options.autoDestroy !== false;
    s.readable = true;
    s.readableEnded = false;
    s.readableFlowing = null;
    s.readableLength = 0;
    s.readableObjectMode = !!options.objectMode || (s instanceof Duplex && !!options.readableObjectMode);
    s.readableHighWaterMark = waterMark(s, options, "readable", s.readableObjectMode);
    s._chunks = [];
    if (options.read) s._read = options.read;
    if (options.encoding) s.setEncoding(options.encoding);
  }
  class ReadableImpl extends Stream {
    constructor(options) { super(); initReadable(this, options); }
    get _readableState() {
      const s = this;
      return this._readView ??= {
        get endEmitted() { return s.readableEnded; },
        get length() { return s.readableLength; },
        get highWaterMark() { return s.readableHighWaterMark; },
      };
    }
    // @ref LLP 0019.003#52-http-client — buffer bytes until consumers attach and propagate read demand.
    setEncoding(enc) {
      this._encoding = normEnc(enc);
      this._decoder = new modules["node:string_decoder"].StringDecoder(this._encoding);
      if (this._chunks.length) {
        let text = "";
        for (const chunk of this._chunks) text += this._decoder.write(chunk);
        if (this._eof) text += this._decoder.end();
        this._chunks = text ? [text] : [];
        this.readableLength = text.length;
      }
      return this;
    }
    on(name, fn) {
      super.on(name, fn);
      if (name === "data" && this.readableFlowing === null) this.resume();
      if (name === "readable") this._schedule(!!this.readableLength || this._eof);
      return this;
    }
    pause() {
      if (this.readableFlowing !== false) this.emit("pause");
      this._paused = true;
      this.readableFlowing = false;
      return this;
    }
    isPaused() { return this.readableFlowing === false; }
    resume() {
      if (this.destroyed) return this;
      this.readableFlowing = true;
      if (this._paused) { this._paused = false; this.emit("resume"); }
      this._schedule(false);
      return this;
    }
    _schedule(readable) {
      if (readable) this._notifyReadable = true;
      if (this._scheduled || this.destroyed || this.errored) return;
      this._scheduled = true;
      proc.nextTick(() => {
        this._scheduled = false;
        if (this.destroyed || this.errored) return;
        if (this._notifyReadable) {
          this._notifyReadable = false;
          this.emit("readable");
        }
        while (this.readableFlowing && !this.destroyed && this._chunks.length) {
          const data = this._chunks.shift();
          this.readableLength -= this.readableObjectMode ? 1 : data.length;
          this.emit("data", data);
        }
        if (this.destroyed || this.errored) return;
        if (this._needsDrain && this.readableLength < this.readableHighWaterMark) {
          this._needsDrain = false;
          this.emit("drain");
        }
        if (this._eof && !this.readableLength && !this.readableEnded) {
          this.readable = false;
          this._ended = this.readableEnded = true;
          this._onConsumed?.();
          this.emit("end");
          if (this._readAutoDestroy) this._close();
        } else if (!this._paused && this.readableLength < this.readableHighWaterMark) {
          this._requestRead();
        }
      });
    }
    _requestRead() {
      if (this.destroyed || this.errored || this._eof || this._reading) return;
      if (this._pullBody) this._pullBody();
      else if (this._read) {
        this._reading = true;
        this._read(this.readableHighWaterMark);
      }
    }
    push(chunk, enc) {
      this._reading = false;
      this._queuedStream = true;
      if (typeof chunk === "string" && !this.readableObjectMode) chunk = Buffer.from(chunk, enc);
      if (this.destroyed) return false;
      if (this._eof) {
        if (chunk !== null)
          this._readError("ERR_STREAM_PUSH_AFTER_EOF", "stream.push() after EOF");
        return false;
      }
      if (chunk === null) {
        this._eof = true;
        chunk = this._decoder?.end();
      } else if (this._decoder) chunk = this._decoder.write(chunk);
      if (this.readableObjectMode ? !this._eof : chunk?.length) {
        this._chunks.push(chunk);
        this.readableLength += this.readableObjectMode ? 1 : chunk.length;
      }
      this._schedule(true);
      return !this._paused && !this._eof && (!this.readableLength || this.readableLength < this.readableHighWaterMark);
    }
    _readError(code, message) {
      const err = Object.assign(new Error(message), {code});
      this.errored = err;
      this.readable = false;
      if (this._readAutoDestroy) this.destroy(err);
      else this.emit("error", err);
    }
    unshift(chunk, enc) {
      if (this.destroyed) return false;
      if (chunk === null) return this.push(null);
      if (this.readableEnded) {
        this._readError("ERR_STREAM_UNSHIFT_AFTER_END_EVENT", "stream.unshift() after end event");
        return false;
      }
      if (!this.readableObjectMode) {
        if (typeof chunk === "string") {
          if (!this._decoder || normEnc(enc) !== this._encoding) chunk = Buffer.from(chunk, enc);
        } else if (ArrayBuffer.isView(chunk)) {
          if (!Buffer.isBuffer(chunk)) chunk = Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
        } else throw Object.assign(new TypeError("Invalid stream chunk"), {code:"ERR_INVALID_ARG_TYPE"});
        if (this._decoder && typeof chunk !== "string") chunk = chunk.toString(this._encoding);
      }
      if (this.readableObjectMode || chunk.length) {
        this._chunks.unshift(chunk);
        this.readableLength += this.readableObjectMode ? 1 : chunk.length;
        this._afterUnshift();
      }
      return !this._eof && this.readableLength < this.readableHighWaterMark;
    }
    _afterUnshift() { this._schedule(true); }
    read(size) {
      if (this.destroyed) return null;
      if (typeof size === "string") size = parseInt(size, 10);
      if (size > this.readableHighWaterMark) {
        if (size > 0x40000000) throw Object.assign(new RangeError(
          'The value of "size" is out of range. It must be <= 1GiB. Received ' + size), {code:"ERR_OUT_OF_RANGE"});
        this.readableHighWaterMark = 2 ** Math.ceil(Math.log2(size));
      }
      if (!this.readableLength || size === 0) {
        this._requestRead();
        return null;
      }
      if (this.readableObjectMode) {
        this.readableLength--;
        this._schedule(false);
        return this._chunks.shift();
      }
      if (size > this.readableLength && !this._eof) {
        this._requestRead();
        return null;
      }
      const data = this._decoder ? this._chunks.join("") : Buffer.concat(this._chunks);
      const n = Math.min(size ?? data.length, data.length);
      this._chunks = n < data.length ? [data.slice(n)] : [];
      this.readableLength -= n;
      this._schedule(false);
      return data.slice(0, n);
    }
    _close() {
      this.destroyed = true;
      this.readable = false;
      proc.nextTick(() => {
        if (this.closed) return;
        this.closed = true;
        this.emit("close");
      });
    }
    destroy(err) {
      if (this.destroyed) return this;
      this._chunks.length = this.readableLength = 0;
      if (err) proc.nextTick(() => this.emit("error", err));
      this._close();
      return this;
    }
    // @ref LLP 0019.003#51-duplex-tcp — wait for every blocked destination before reading again.
    pipe(dest, options) {
      const pipes = this._pipes ||= new Set();
      const link = {dest, blocked:false};
      pipes.add(link);
      const canResume = () => {
        for (const pipe of pipes) if (pipe.blocked) return false;
        return true;
      };
      const drain = () => {
        if (!link.blocked) return;
        link.blocked = false;
        if (canResume()) this.resume();
      };
      const data = chunk => {
        if (dest.write(chunk) === false && pipes.has(link)) {
          link.blocked = true;
          this.pause();
        }
      };
      const end = () => {
        if (options?.end !== false && typeof dest.end === "function") dest.end();
        unlink();
      };
      const unlink = link.unlink = () => {
        if (!pipes.delete(link)) return;
        this.off("data", data).off("end", end).off("close", unlink);
        dest.off("drain", drain).off("close", unlink).off("finish", unlink);
        if (!this.listenerCount("data") && !this._ended) this.pause();
        else if (link.blocked && canResume() && !this._ended) this.resume();
        dest.emit("unpipe", this);
      };
      dest.on("drain", drain).once("close", unlink).once("finish", unlink);
      this.on("data", data).once("end", end).once("close", unlink);
      dest.emit("pipe", this);
      if (this._ended) proc.nextTick(end);
      else if (canResume()) this.resume();
      return dest;
    }
    unpipe(dest) {
      if (this._pipes) {
        for (const pipe of this._pipes) {
          if (!dest || pipe.dest === dest) pipe.unlink();
        }
      }
      return this;
    }
    [Symbol.asyncIterator]() {
      const stream = this;
      const queue = [], waiting = [];
      let done = this._ended || this.destroyed, err;
      const wake = () => {
        while (waiting.length && (queue.length || done)) {
          const {resolve,reject} = waiting.shift();
          if (err) reject(err);
          else if (queue.length) resolve({ value:queue.shift(), done:false });
          else resolve({ value:undefined, done:true });
        }
      };
      const data = chunk => {
        queue.push(chunk);
        wake();
        // Pull-based sources can stop reading while the consumer processes a chunk.
        if (!waiting.length && stream._queuedStream) stream.pause();
      };
      const end = () => {
        done = true;
        stream.off("data", data).off("end", end).off("close", end).off("error", fail);
        wake();
      };
      const fail = e => { err = e; end(); };
      if (!done) this.on("data", data).on("end", end).on("close", end).on("error", fail);
      return {
        [Symbol.asyncIterator]() { return this; },
        next() {
          return new Promise((resolve, reject) => {
            waiting.push({resolve, reject});
            wake();
            if (waiting.length && stream._paused) stream.resume();
          });
        },
        async return() {
          if (!done) {
            queue.length = 0;
            end();
            stream.destroy();
          }
          return { value:undefined, done:true };
        },
      };
    }
  }
  function Readable(options) {
    if (!new.target && this instanceof Readable) { initEmitter(this); initReadable(this, options); return this; }
    return Reflect.construct(ReadableImpl, [options], new.target || Readable);
  }
  Object.setPrototypeOf(Readable, Stream);
  Readable.prototype = ReadableImpl.prototype;
  Object.defineProperty(Readable.prototype, "constructor", {value:Readable});
  Readable.from = function (iterable, opts) {
    if (typeof iterable === "string" || Buffer.isBuffer(iterable)) iterable = [iterable];
    const iterator = iterable[Symbol.asyncIterator]?.() || iterable[Symbol.iterator]();
    const r = new Readable({objectMode:true, highWaterMark:1, ...opts});
    r._read = async () => {
      try {
        const {value,done} = await iterator.next();
        if (!done && value === null) throw Object.assign(new TypeError("Invalid null chunk"), {code:"ERR_STREAM_NULL_VALUES"});
        r.push(done ? null : await value);
      } catch (e) {
        r.destroy(e);
      }
    };
    r.destroy = function (err) {
      if (!this.destroyed && !this._eof && iterator.return)
        Promise.resolve().then(() => iterator.return()).catch(e => this.emit("error", e));
      return Readable.prototype.destroy.call(this, err);
    };
    return r;
  };

  // @ref LLP 0019.003#41-file-io — serialize writes and account for the in-flight chunk.
  function initWritable(s, opts = {}) {
    s._writes = [];
    s.writableLength = s.writableCorked = 0;
    s.writableObjectMode = !!opts.objectMode || (s instanceof Duplex && !!opts.writableObjectMode);
    s.writableHighWaterMark = waterMark(s, opts, "writable", s.writableObjectMode);
    s.writableEnded = s.writableFinished = s.writableNeedDrain = false;
    s._writeErrorEmitted = false;
    s.closed = s.destroyed = false;
    s.errored = null;
    s._defaultEncoding = opts.defaultEncoding || "utf8";
    s._decodeStrings = opts.decodeStrings !== false;
    s._autoDestroy = opts.autoDestroy !== false;
    s._emitClose = opts.emitClose !== false;
    if (opts.write) s._write = opts.write;
    if (opts.final) s._final = opts.final;
    if (opts.destroy) s._destroy = opts.destroy;
  }
  function closeWritable(s, err) {
    const finish = error => proc.nextTick(() => {
      s.closed = true;
      if (error) { s._writeErrorEmitted = true; s.emit("error", error); }
      if (s._emitClose) s.emit("close");
    });
    if (s._destroy) s._destroy(err, finish);
    else finish(err);
  }
  class WritableImpl extends Stream {
    get _writableState() { return writableState(this); }
    constructor(opts) { super(); initWritable(this, opts); }
    get writable() { return !this.destroyed && !this.writableEnded; }
    _destroy(err, done) { done(err); }
    setDefaultEncoding(enc) {
      if (!Buffer.isEncoding(enc)) throw Object.assign(new TypeError("Unknown encoding: " + enc), {code:"ERR_UNKNOWN_ENCODING"});
      this._defaultEncoding = enc;
      return this;
    }
    cork() { this.writableCorked++; }
    uncork() { if (this.writableCorked && !--this.writableCorked) this._pumpWrites(); }
    write(chunk, enc, cb) {
      if (typeof enc === "function") { cb = enc; enc = undefined; }
      if (!this.writable) {
        const err = this.writableEnded
          ? Object.assign(new Error("write after end"), {code:"ERR_STREAM_WRITE_AFTER_END"})
          : Object.assign(new Error("Cannot call write after a stream was destroyed"), {code:"ERR_STREAM_DESTROYED"});
        if (cb) proc.nextTick(cb, err);
        if (!this.destroyed) this.destroy(err);
        return false;
      }
      enc ||= this._defaultEncoding;
      if (chunk === null || (!this.writableObjectMode && typeof chunk !== "string" && !ArrayBuffer.isView(chunk)))
        throw Object.assign(new TypeError("Invalid stream chunk"), {code:"ERR_INVALID_ARG_TYPE"});
      if (!this.writableObjectMode && (this._decodeStrings || typeof chunk !== "string")) {
        if (!Buffer.isBuffer(chunk)) chunk = typeof chunk === "string" ? Buffer.from(chunk, enc)
          : Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
        enc = "buffer";
      }
      const len = this.writableObjectMode ? 1 : chunk.length;
      this._writes.push({chunk, enc, cb, len});
      this.writableLength += len;
      if (this.writableLength >= this.writableHighWaterMark) this.writableNeedDrain = true;
      this._pumpWrites();
      return !this.writableNeedDrain && !this.destroyed;
    }
    _pumpWrites() {
      if (this._writing || this._opening || this.destroyed || this.writableCorked || this.writableFinished) return;
      const item = this._writes.shift();
      if (!item && !this.writableEnded) return;
      this._writing = true;
      let sync = true;
      const done = err => {
        if (sync) return proc.nextTick(done, err);
        if (item) {
          this.writableLength -= item.len;
          if (!err && !this.writableLength && this.writableNeedDrain && this.writable) {
            this.writableNeedDrain = false;
            this.emit("drain");
          }
          if (item.cb) item.cb(err ?? null);
        }
        this._writing = false;
        if (this.destroyed) return closeWritable(this, this.errored || err);
        if (err) return this.destroy(err);
        if (item) return this._pumpWrites();
        this.writableFinished = true;
        this.writableNeedDrain = false;
        this.emit("prefinish");
        this.emit("finish");
        if (this._autoDestroy) this.destroy();
      };
      if (item) this._write(item.chunk, item.enc, done);
      else if (this._final) this._final(done);
      else done();
      sync = false;
    }
    end(chunk, enc, cb) {
      if (typeof chunk === "function") { cb = chunk; chunk = undefined; }
      else if (typeof enc === "function") { cb = enc; enc = undefined; }
      if (chunk != null) this.write(chunk, enc);
      if (cb) {
        if (this.writableFinished) proc.nextTick(cb);
        else {
          const complete = err => { this.off("error", complete).off("finish", complete); cb(err); };
          this.once("finish", complete).once("error", complete);
        }
      }
      this.writableEnded = true;
      this.writableCorked = 0;
      this._pumpWrites();
      return this;
    }
    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this.errored = err ?? null;
      for (const item of this._writes.splice(0)) {
        this.writableLength -= item.len;
        if (item.cb) proc.nextTick(item.cb, err || Object.assign(new Error("Stream destroyed"), {code:"ERR_STREAM_DESTROYED"}));
      }
      if (!this._writing) closeWritable(this, err);
      return this;
    }
  }
  // Older stream subclasses initialize the emitter with Writable.call(this).
  function Writable(options) {
    if (!new.target && this instanceof Writable) { initEmitter(this); initWritable(this, options); return this; }
    return Reflect.construct(WritableImpl, [options], new.target || Writable);
  }
  Object.setPrototypeOf(Writable, Stream);
  Writable.prototype = WritableImpl.prototype;
  Object.defineProperty(Writable.prototype, "constructor", {value:Writable});
  Object.defineProperty(Writable, Symbol.hasInstance, {
    value(value) {
      return Function.prototype[Symbol.hasInstance].call(this, value)
        || (this === Writable && value instanceof Duplex);
    },
  });
  class Duplex extends Readable {
    constructor(opts = {}) { super(opts); initWritable(this, opts); this._canWrite = opts.writable !== false; }
    get writable() { return this._canWrite && !this.destroyed && !this.writableEnded; }
    set writable(value) { this._canWrite = value; }
    get _writableState() { return writableState(this); }
    write(chunk, enc, cb) {
      const fn = typeof enc === "function" ? enc : cb;
      if (typeof this._write === "function") {
        this._write(chunk, typeof enc === "string" ? enc : "buffer", fn || (()=>{}));
        return true;
      }
      if (typeof fn === "function") fn();
      return true;
    }
    end(chunk, enc, cb) {
      if (chunk !== undefined && typeof chunk !== "function") this.write(chunk, enc);
      this.writableEnded = this.writableFinished = true;
      this.emit("finish");
      const fn = typeof chunk === "function" ? chunk : typeof enc === "function" ? enc : cb;
      if (typeof fn === "function") fn();
      return this;
    }
  }
  class Transform extends Duplex {
    write(chunk, enc, cb) {
      if (chunk !== undefined) {
        const out = typeof chunk === "string"
          ? (this._encoding ? chunk : Buffer.from(chunk, typeof enc === "string" ? enc : "utf8"))
          : (this._encoding && ArrayBuffer.isView(chunk) ? Buffer.from(chunk).toString(this._encoding) : chunk);
        this.emit("data", out);
      }
      const fn = typeof enc === "function" ? enc : cb;
      if (typeof fn === "function") fn();
      return true;
    }
    end(chunk, enc, cb) {
      if (chunk !== undefined && typeof chunk !== "function") this.write(chunk, enc);
      this._ended = true;
      this.writableEnded = this.writableFinished = true;
      this.emit("finish");
      this.emit("end");
      this.emit("close");
      const fn = typeof chunk === "function" ? chunk : typeof enc === "function" ? enc : cb;
      if (typeof fn === "function") fn();
      return this;
    }
  }
  class PassThrough extends Transform {
    write(chunk, enc, cb) {
      const ok = this.push(chunk, typeof enc === "string" ? enc : undefined);
      if (!ok) this._needsDrain = true;
      const fn = typeof enc === "function" ? enc : cb;
      if (fn) proc.nextTick(fn);
      return ok;
    }
    end(chunk, enc, cb) {
      if (chunk != null && typeof chunk !== "function") this.write(chunk, typeof enc === "string" ? enc : undefined);
      this.writableEnded = true;
      this.push(null);
      proc.nextTick(() => {
        this.writableFinished = true;
        this.emit("finish");
        const fn = typeof chunk === "function" ? chunk : typeof enc === "function" ? enc : cb;
        if (fn) fn();
      });
      return this;
    }
  }

  // --- Real timers backed by Rust EventLoop min-heap ---
  const timerCallbacks = new Map();
  class TimeoutHandle {
    constructor(id, repeat) {
      this._id = id;
      this._repeat = repeat;
      this._refed = true;
    }
    ref() { if (!this._refed) { this._refed = true; host.timerSetRef(this._id, true); } return this; }
    unref() { if (this._refed) { this._refed = false; host.timerSetRef(this._id, false); } return this; }
    hasRef() { return this._refed; }
    [Symbol.toPrimitive]() { return this._id; }
  }

  function _setTimeout(fn, delay = 0, ...args) {
    if (typeof fn !== "function") throw new TypeError("setTimeout callback must be a function");
    return scheduleTimer(fn, delay, args, false, "Timeout");
  }
  function scheduleTimer(fn, delay, args, repeat, type) {
    const ms = Math.max(0, Number(delay) || 0);
    const run = handle._ctx.captureCallback?.(fn,type,repeat) || fn;
    const id = host.timerSchedule(ms, repeat);
    const timer = new TimeoutHandle(id, repeat);
    timerCallbacks.set(id, { fn:run, args, repeat, timer, cleanup:run !== fn ? run.destroy : undefined });
    return timer;
  }
  function _setInterval(fn, delay = 0, ...args) {
    if (typeof fn !== "function") throw new TypeError("setInterval callback must be a function");
    const ms = Math.max(1, Number(delay) || 1);
    return scheduleTimer(fn,ms,args,true,"Timeout");
  }
  function _clearTimer(handle) {
    if (handle == null) return;
    const id = typeof handle === "object" ? handle._id : Number(handle);
    if (!Number.isFinite(id)) return;
    timerCallbacks.get(id)?.cleanup?.();
    timerCallbacks.delete(id);
    host.timerCancel(id);
  }
  function _setImmediate(fn, ...args) {
    if (typeof fn !== "function") throw new TypeError("setImmediate callback must be a function");
    return scheduleTimer(fn,0,args,false,"Immediate");
  }

  const timersPromises = {
    setTimeout(delay = 0, value) {
      return new Promise((resolve) => _setTimeout(() => resolve(value), delay));
    },
    setImmediate(value) {
      return new Promise((resolve) => _setTimeout(() => resolve(value), 0));
    },
  };

  // --- process (with live streaming stdin, real TTY size, refreshed osInfo) ---
  const envObj = {};
  let osInfo = host.osInfo();

  // Environment changes belong to this VM. Child launches copy its current
  // entries without mutating the Rust process's shared environment.
  function putEnv(target, key, value) {
    if (typeof key === "symbol" || typeof value === "symbol")
      throw new TypeError("Cannot convert a Symbol value to a string");
    const name = String(key).split("\0", 1)[0];
    if (name && !name.includes("=")) {
      Object.defineProperty(target, name, {
        value:String(value).split("\0", 1)[0], writable:true, configurable:true, enumerable:true,
      });
    }
    return true;
  }
  const environment = standalone ? new Proxy(envObj, {
    set:putEnv,
    defineProperty(target, key, descriptor) {
      if (!descriptor.configurable || !descriptor.writable || !descriptor.enumerable || !("value" in descriptor)) {
        throw Object.assign(new TypeError("'process.env' only accepts a configurable, writable, and enumerable data descriptor"),
          {code:"ERR_INVALID_OBJECT_DEFINE_PROPERTY"});
      }
      return putEnv(target,key,descriptor.value);
    },
  }) : envObj;
  function loadEnv() {
    for (const k of Object.keys(envObj)) delete envObj[k];
    const pairs = host.getEnvPairs();
    for (let i = 0; i < pairs.length; i += 2) {
      const key = pairs[i];
      if (key in Object.prototype) putEnv(envObj, key, pairs[i+1]);
      else envObj[key] = pairs[i+1];
    }
  }
  loadEnv();

  let stdinStarted = false;
  let stdinRefed = false;
  function ensureStdinStarted() {
    if (!stdinStarted) {
      stdinStarted = true;
      stdinRefed = true;
      host.stdinStart();
    }
  }

  const stdinStream = new Readable();
  stdinStream.isTTY = host.isTty(0);
  const origStdinOn = stdinStream.on.bind(stdinStream);
  stdinStream.on = function (type, fn) {
    origStdinOn(type, fn);
    if (type === "data" || type === "end" || type === "readable") ensureStdinStarted();
    return this;
  };
  stdinStream.resume = function () {
    this._paused = false;
    ensureStdinStarted();
    return this;
  };
  stdinStream.pause = function () {
    this._paused = true;
    if (stdinRefed) { stdinRefed = false; host.stdinSetRef(false); }
    return this;
  };
  stdinStream.ref = function () { if (!stdinRefed) { stdinRefed = true; host.stdinSetRef(true); } return this; };
  stdinStream.unref = function () { if (stdinRefed) { stdinRefed = false; host.stdinSetRef(false); } return this; };
  stdinStream.isRaw = false;
  stdinStream.setRawMode = function (mode) {
    this.isRaw = !!host.stdinSetRawMode(!!mode);
    return this;
  };

  const ttySz = host.ttySize();
  const stdoutStream = new Writable();
  stdoutStream.isTTY = host.isTty(1);
  stdoutStream.columns = ttySz.columns;
  stdoutStream.rows = ttySz.rows;
  stdoutStream.getWindowSize = () => [stdoutStream.columns, stdoutStream.rows];
  stdoutStream.write = function (chunk, enc, cb) {
    const bytes = typeof chunk === "string" ? toUtf8Bytes(chunk) : Buffer.from(chunk);
    host.stdoutWrite(bytes);
    const fn = typeof enc === "function" ? enc : cb;
    if (typeof fn === "function") fn();
    return true;
  };

  const stderrStream = new Writable();
  stderrStream.isTTY = host.isTty(2);
  stderrStream.columns = ttySz.columns;
  stderrStream.rows = ttySz.rows;
  stderrStream.getWindowSize = () => [stderrStream.columns, stderrStream.rows];
  stderrStream.write = function (chunk, enc, cb) {
    const bytes = typeof chunk === "string" ? toUtf8Bytes(chunk) : Buffer.from(chunk);
    host.stderrWrite(bytes);
    const fn = typeof enc === "function" ? enc : cb;
    if (typeof fn === "function") fn();
    return true;
  };

  const proc = new EventEmitter();
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — libraries select their Node transport by tag.
  Object.defineProperty(proc, Symbol.toStringTag, {value:"process", writable:true});
  function syncSigwinchWatch() {
    const active =
      proc.listenerCount("SIGWINCH") > 0 ||
      stdoutStream.listenerCount("resize") > 0 ||
      stderrStream.listenerCount("resize") > 0;
    host.signalWatch("SIGWINCH", active);
  }
  for (const s of [stdoutStream, stderrStream]) {
    const oOn = s.on.bind(s);
    const oPre = s.prependListener.bind(s);
    const oOff = s.off.bind(s);
    const oRm = s.removeAllListeners.bind(s);
    s.on = function (type, fn) { oOn(type, fn); if (type === "resize") syncSigwinchWatch(); return this; };
    s.prependListener = function (type, fn) { oPre(type, fn); if (type === "resize") syncSigwinchWatch(); return this; };
    s.off = function (type, fn) { oOff(type, fn); if (type === "resize") syncSigwinchWatch(); return this; };
    s.removeAllListeners = function (type) { oRm(type); if (type === undefined || type === "resize") syncSigwinchWatch(); return this; };
  }
  const origProcOn = proc.on.bind(proc);
  const origProcPrepend = proc.prependListener.bind(proc);
  const origProcOff = proc.off.bind(proc);
  const origProcRemoveAll = proc.removeAllListeners.bind(proc);
  proc.on = function (type, fn) {
    origProcOn(type, fn);
    if (type === "SIGINT" || type === "SIGTERM") host.signalWatch(type, true);
    else if (type === "SIGWINCH") syncSigwinchWatch();
    return this;
  };
  proc.prependListener = function (type, fn) {
    origProcPrepend(type, fn);
    if (type === "SIGINT" || type === "SIGTERM") host.signalWatch(type, true);
    else if (type === "SIGWINCH") syncSigwinchWatch();
    return this;
  };
  proc.off = function (type, fn) {
    origProcOff(type, fn);
    if ((type === "SIGINT" || type === "SIGTERM") && proc.listenerCount(type) === 0) host.signalWatch(type, false);
    else if (type === "SIGWINCH") syncSigwinchWatch();
    return this;
  };
  proc.removeAllListeners = function (type) {
    origProcRemoveAll(type);
    if (type === undefined || type === "SIGINT") host.signalWatch("SIGINT", false);
    if (type === undefined || type === "SIGTERM") host.signalWatch("SIGTERM", false);
    if (type === undefined || type === "SIGWINCH") syncSigwinchWatch();
    return this;
  };
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — JS packages use this
  // target for engine ranges. Keep the actual runtime and its features visible.
  const nodeTarget = "26.7.0";
  function readonly(obj, key, value) {
    Object.defineProperty(obj, key, { value, enumerable:true, configurable:true, writable:false });
  }
  function refreshProcess() {
    proc.argv = host.getArgv();
    proc.execPath = proc.argv[0] || "ibex";
    readonly(proc, "argv0", osInfo.argv0 ?? proc.execPath);
    readonly(proc, "pid", host.pid());
    if (osInfo.ppid !== undefined) proc.ppid = osInfo.ppid;
    readonly(proc, "platform", osInfo.platform);
    readonly(proc, "arch", osInfo.arch);
  }
  refreshProcess();
  const versions = {}, release = {};
  readonly(versions, "node", nodeTarget);
  readonly(versions, "ibex", osInfo.ibexVersion);
  readonly(release, "name", "ibex");
  readonly(proc, "version", "v" + nodeTarget);
  readonly(proc, "versions", versions);
  readonly(proc, "release", release);
  proc.execArgv = [];
  proc.env = environment;
  if (host.getuid) {
    proc.getuid = host.getuid;
    proc.geteuid = host.geteuid;
    proc.getgid = host.getgid;
    proc.getegid = host.getegid;
    proc.getgroups = host.getgroups;
  }
  proc.config = Object.freeze({
    variables: Object.freeze({target_arch: osInfo.arch, node_shared: false}),
    target_defaults: Object.freeze({default_configuration: osInfo.debug ? "Debug" : "Release"}),
  });
  proc.features = Object.freeze({
    inspector: false, debug: osInfo.debug, uv: false, ipv6: !!host.ipFamily,
    tls_alpn: false, tls_sni: false, tls_ocsp: false, tls: false,
    openssl_is_boringssl: false, cached_builtins: true, require_module: false,
    quic: false, typescript: false,
  });
  if (host.umask) {
    proc.umask = function umask(mask) {
      if (mask === undefined) return host.umask();
      if (typeof mask === "string") {
        if (!/^[0-7]+$/.test(mask)) {
          const err = new TypeError("The argument 'mask' must be a 32-bit unsigned integer or an octal string");
          err.code = "ERR_INVALID_ARG_VALUE";
          throw err;
        }
        mask = parseInt(mask, 8);
      }
      if (typeof mask !== "number") {
        const err = new TypeError('The "mask" argument must be of type number or string');
        err.code = "ERR_INVALID_ARG_TYPE";
        throw err;
      }
      if (!Number.isInteger(mask) || mask < 0 || mask > 0xffffffff) {
        const err = new RangeError('The value of "mask" is out of range');
        err.code = "ERR_OUT_OF_RANGE";
        throw err;
      }
      return host.umask(mask);
    };
  }
  proc.title = "ibex";
  proc.exitCode = undefined;
  proc.stdin = stdinStream;
  proc.openStdin = () => stdinStream.resume();
  proc.stdout = stdoutStream;
  proc.stderr = stderrStream;
  proc.cwd = () => host.cwd();
  proc.chdir = dir => {
    if (typeof dir !== "string") {
      throw Object.assign(new TypeError('The "directory" argument must be of type string'), {code:"ERR_INVALID_ARG_TYPE"});
    }
    try { host.chdir(dir); }
    catch (err) {
      err.path = host.cwd();
      err.dest = dir;
      err.message = err.message.replace(", chdir ", () => ", chdir '" + err.path + "' -> ");
      throw err;
    }
  };
  proc.uptime = () => host.hrTimeNs() / 1e9;
  proc.memoryUsage = () => {
    const stats = host.heapStats?.();
    return { rss: host.rss?.() ?? 0, heapTotal: stats?.heap_size_limit ?? 0, heapUsed: stats?.used_heap_size ?? 0,
      external: stats?.external_memory ?? 0, arrayBuffers: 0 };
  };
  if (host.rss) proc.memoryUsage.rss = () => host.rss();
  proc.exit = (code) => {
    const c = code !== undefined ? (code | 0) : (proc.exitCode !== undefined ? (proc.exitCode | 0) : 0);
    proc.exitCode = c;
    onExit(c);
    host.exit(getExitCode());
  };
  // @ref LLP 0019.003#4-scheduling — drain ticks added by ticks before touching promises.
  let ticks = [];
  proc.nextTick = (fn, ...args) => {
    if (typeof fn !== "function") {
      const err = new TypeError('The "callback" argument must be of type function');
      err.code = "ERR_INVALID_ARG_TYPE";
      throw err;
    }
    ticks.push({ fn:handle._ctx.captureCallback?.(fn,"TickObject") || fn, args });
  };
  function drainTicks() {
    if (ticks.length === 0) return false;
    while (ticks.length !== 0) {
      const batch = ticks;
      ticks = [];
      for (const { fn, args } of batch) fn(...args);
    }
    return true;
  }
  globalThis.__ibex_drain_ticks = drainTicks;
  proc.emitWarning = (msg, options, code) => {
    const warning = msg instanceof Error ? msg : new Error(String(msg));
    if (warning !== msg) {
      warning.name = typeof options === "string" ? options : options?.type || "Warning";
      if (options?.code || code) warning.code = options?.code || code;
      if (options?.detail) warning.detail = options.detail;
    }
    proc.nextTick(() => {
      stderrStream.write(warning.name + ": " + warning.message + "\n");
      proc.emit("warning", warning);
    });
  };
  proc.hrtime = function hrtime(prev) {
    const ns = BigInt(Math.floor(host.hrTimeNs()));
    const sec = Number(ns / 1000000000n);
    const rem = Number(ns % 1000000000n);
    if (!prev) return [sec, rem];
    let ds = sec - prev[0];
    let dn = rem - prev[1];
    if (dn < 0) { ds -= 1; dn += 1000000000; }
    return [ds, dn];
  };
  proc.hrtime.bigint = () => BigInt(Math.floor(host.hrTimeNs()));

  // Child registry shared with cli_child.js for async spawn events
  const activeChildren = new Map();

  // EventLoop callback dispatch hooks invoked from Rust
  function onTimer(id) {
    const entry = timerCallbacks.get(id);
    if (!entry) return;
    if (!entry.repeat) timerCallbacks.delete(id);
    entry.fn.apply(entry.timer,entry.args);
  }
  function onStdinChunk(raw) {
    const buf = new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
    const chunk = stdinStream._encoding ? buf.toString(stdinStream._encoding) : buf;
    stdinStream.emit("data", chunk);
  }
  function onStdinEof() {
    stdinRefed = false;
    stdinStream._ended = true;
    stdinStream.emit("end");
    stdinStream.emit("close");
  }
  function onChildEvent(id, kind, payload) {
    activeChildren.get(id)?.(kind, payload);
  }
  function onSignal(sig) {
    if (sig === "SIGWINCH") {
      const sz = host.ttySize();
      stdoutStream.columns = sz.columns;
      stdoutStream.rows = sz.rows;
      stderrStream.columns = sz.columns;
      stderrStream.rows = sz.rows;
      stdoutStream.emit("resize");
      stderrStream.emit("resize");
    }
    proc.emit(sig, sig);
  }
  function onBeforeExit(code) { proc.emit("beforeExit", code); }
  let exiting = false;
  function onExit(code) {
    if (exiting) return;
    exiting = true;
    proc.emit("exit", code);
  }

  function refreshRuntime() {
    handle._ctx.restoreContext?.();
    osInfo = host.osInfo();
    refreshProcess();
    readonly(versions, "ibex", osInfo.ibexVersion);
    globalThis.__ibex_main_url = handle._ctx.pathToFileURL && proc.argv[1]
      ? handle._ctx.pathToFileURL(proc.argv[1]).href
      : "file://" + (proc.argv[1] || "");
    loadEnv();
    handle._ctx.restoreIpc?.();
    const sz = host.ttySize();
    stdinStream.isTTY = host.isTty(0);
    stdoutStream.isTTY = host.isTty(1); stdoutStream.columns = sz.columns; stdoutStream.rows = sz.rows;
    stderrStream.isTTY = host.isTty(2); stderrStream.columns = sz.columns; stderrStream.rows = sz.rows;
    stdinStarted = false;
    stdinRefed = false;
    stdinStream._ended = false;
    proc.exitCode = undefined;
    exiting = false;
  }

  function getExitCode() { return proc.exitCode === undefined ? 0 : (proc.exitCode | 0); }

  // @ref LLP 0019.003#3-built-in-identity-and-discovery — only ESM creates a namespace wrapper.
  const modules = {
    "node:buffer": bufferMod,
    "node:events": Object.assign(EventEmitter, { EventEmitter }),
    "node:process": proc,
    "node:stream": Object.assign(Stream, { Readable, Writable, Duplex, Transform, PassThrough, getDefaultHighWaterMark, setDefaultHighWaterMark }),
    "node:timers": {
      setTimeout: _setTimeout, clearTimeout: _clearTimer,
      setInterval: _setInterval, clearInterval: _clearTimer,
      setImmediate: _setImmediate, clearImmediate: _clearTimer, promises: timersPromises,
    },
    "node:timers/promises": timersPromises,
  };

  // @ref LLP 0019.003#45-worker-threads — source execution extends this baseline in cli_workers.js.
  const environmentData = new Map();
  if (host.heapStats) modules["node:v8"] = {getHeapStatistics: () => host.heapStats()};
  modules["node:worker_threads"] = {
    isMainThread: true, isInternalThread: false, threadId: 0, threadName: "",
    parentPort: null, workerData: null, resourceLimits: {},
    SHARE_ENV: Symbol.for("nodejs.worker_threads.SHARE_ENV"),
    getEnvironmentData(key) { return environmentData.get(key); },
    setEnvironmentData(key, value) {
      if (value === undefined) environmentData.delete(key);
      else environmentData.set(key, value);
    },
  };

  if (typeof globalThis.global === "undefined") globalThis.global = globalThis;
  if (typeof globalThis.Buffer === "undefined") globalThis.Buffer = Buffer;
  if (typeof globalThis.process === "undefined") globalThis.process = proc;
  globalThis.setTimeout = _setTimeout;
  globalThis.clearTimeout = _clearTimer;
  globalThis.setInterval = _setInterval;
  globalThis.clearInterval = _clearTimer;
  globalThis.setImmediate = _setImmediate;
  globalThis.clearImmediate = _clearTimer;
  if (typeof globalThis.queueMicrotask === "undefined") globalThis.queueMicrotask = (fn) => Promise.resolve().then(fn);
  globalThis.__ibex_main_url = "file://" + (proc.argv[1] || "");
  globalThis.__ibex_node_modules = modules;

  // @ref LLP 0019.003#4-scheduling — let the next event run after a handled
  // exception. Keep the original throw when no uncaughtException handler exists.
  function turn(fn) {
    if (!standalone) return fn;
    return (...args) => {
      try { return fn(...args); }
      catch (err) {
        proc.emit("uncaughtExceptionMonitor", err, "uncaughtException");
        if (!proc.emit("uncaughtException", err, "uncaughtException")) throw err;
      }
    };
  }
  const handle = {
    onTimer:turn(onTimer), onStdinChunk:turn(onStdinChunk), onStdinEof:turn(onStdinEof),
    onChildEvent:turn(onChildEvent), onSignal:turn(onSignal), onBeforeExit, onExit,
    refreshRuntime, getExitCode, drainTicks,
    _ctx: { Buffer, EventEmitter, Stream, Readable, Writable, proc, normEnc, getOsInfo: () => osInfo, activeChildren, modules },
  };
  globalThis.__ibex_cli_handle = handle;
  return handle;
}
