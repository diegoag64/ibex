// Core Tier 1 CLI shim: EventEmitter, Stream, process (with live incremental stdin +
// real timers + ref/unref), and runtime event dispatcher (`LLP 0019`).

export function init(host, standalone, buffers) {
  const { bufferMod, normEnc, toUtf8Bytes } = buffers;
  const { Buffer } = bufferMod;

  function initEmitter(target) {
    target._events = Object.create(null);
    target._maxListeners = undefined;
  }
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — legacy
  // subclasses also initialize existing receivers via EventEmitter.call.
  function EventEmitter() {
    if (!Object.hasOwn(this, "_events") || !this._events) initEmitter(this);
  }
  class EmitterMethods {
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
  EventEmitter.prototype = EmitterMethods.prototype;
  Object.defineProperty(EventEmitter.prototype, "constructor", {value:EventEmitter});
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
  function Stream() { EventEmitter.call(this); }
  Object.setPrototypeOf(Stream.prototype, EventEmitter.prototype);
  Object.setPrototypeOf(Stream, EventEmitter);
  Stream.Stream = Stream;
  // @ref LLP 0019.003#47-node-and-web-streams — legacy Stream subclasses
  // emit their own data and may have neither a Readable queue nor resume().
  Stream.prototype.pipe = function(dest,options) {
    const drain = () => { if (this.readable) this.resume?.(); };
    const data = chunk => {
      if (dest.writable && dest.write(chunk) === false) this.pause?.();
    };
    let done = false;
    const cleanup = () => {
      this.off("data",data).off("end",end).off("close",close).off("error",error);
      dest.off("drain",drain).off("close",cleanup).off("error",error);
    };
    function error(err) {
      cleanup();
      if (!this.listenerCount("error")) throw err;
    }
    const end = () => {
      if (!done && options?.end !== false && !dest._isStdio) {
        done = true;
        dest.end();
      }
      cleanup();
    };
    const close = () => {
      if (!done && options?.end !== false && !dest._isStdio) {
        done = true;
        dest.destroy?.();
      }
      cleanup();
    };
    this.on("data",data).on("end",end).on("close",close).on("error",error);
    dest.on("drain",drain).on("close",cleanup).on("error",error);
    dest.emit("pipe",this);
    return dest;
  };
  // @ref LLP 0019.003#51-duplex-tcp — expose live queue state to older stream consumers.
  function writableState(s) {
    return s._writeView ??= {
      get objectMode() { return s.writableObjectMode; },
      get length() { return s.writableLength; },
      get highWaterMark() { return s.writableHighWaterMark; },
      get ended() { return s.writableEnded; },
      get errored() { return s.errored; },
      get destroyed() { return s.destroyed; },
      get bufferedRequestCount() { return s._writes.length; },
      getBuffer() { return s._writes.map(writeEntry); },
      get finished() { return s.writableFinished; },
      get needDrain() { return s.writableNeedDrain; },
      get errorEmitted() { return !!s._writeErrorEmitted; },
    };
  }
  // @ref LLP 0019.003#47-node-and-web-streams — use the bytes of a view, including its offset.
  function streamBytes(chunk, enc) {
    if (Buffer.isBuffer(chunk)) return chunk;
    if (typeof chunk === "string") return Buffer.from(chunk, enc);
    if (ArrayBuffer.isView(chunk)) return Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    throw Object.assign(new TypeError("Invalid stream chunk"), {code:"ERR_INVALID_ARG_TYPE"});
  }
  function initReadable(s, options = {}) {
    s._encoding = null;
    s._ended = s._paused = s.destroyed = s.closed = false;
    s._readAutoDestroy = options.autoDestroy !== false;
    s._emitClose = options.emitClose !== false;
    if (options.destroy) s._destroy = options.destroy;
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
    get readableDidRead() { return !!this._didRead; }
    get readableAborted() { return !!(this.destroyed || this.errored) && !this.readableEnded; }
    get _readableState() {
      const s = this;
      return this._readView ??= {
        get objectMode() { return s.readableObjectMode; },
        // @ref LLP 0019.003#47-node-and-web-streams — clients may begin
        // collecting a body after some chunks have already arrived.
        get buffer() { return s._chunks; },
        get bufferIndex() { return 0; },
        get destroyed() { return s.destroyed; },
        get errored() { return s.errored ?? null; },
        get closeEmitted() { return s.closed && s._emitClose; },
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
          this._didRead = true;
          this.emit("data", data);
        }
        if (this.destroyed || this.errored) return;
        if (this._transformDone && this.readableLength < this.readableHighWaterMark) {
          const done = this._transformDone;
          this._transformDone = null;
          done();
        }
        if (this._eof && !this.readableLength && !this.readableEnded) {
          this.readable = false;
          this._ended = this.readableEnded = true;
          this._onConsumed?.();
          this.emit("end");
          if (this._readAutoDestroy && (!this._canWrite || this.writableFinished)) this._close();
        } else if (!this._paused && (this.readableLength < this.readableHighWaterMark ||
                   (!this.readableLength && this.readableFlowing))) {
          this._requestRead();
        }
      });
    }
    _requestRead() {
      if (this.destroyed || this.errored || this._eof || this._reading) return;
      if (this._transformDone && !this.readableLength) {
        const done = this._transformDone;
        this._transformDone = null;
        done();
      } else if (this._pullBody) this._pullBody();
      else if (this._read) {
        this._reading = true;
        this._read(this.readableHighWaterMark);
      }
    }
    push(chunk, enc) {
      this._reading = false;
      this._queuedStream = true;
      if (this.destroyed) return false;
      if (this._eof) {
        if (chunk !== null)
          this._readError("ERR_STREAM_PUSH_AFTER_EOF", "stream.push() after EOF");
        return false;
      }
      if (chunk === null) {
        this._eof = true;
        chunk = this._decoder?.end();
      } else {
        if (!this.readableObjectMode) chunk = chunk === undefined ? "" : streamBytes(chunk, enc);
        if (this._decoder) chunk = this._decoder.write(chunk);
      }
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
        // A prepended view stays in bytes until consumed, even with a decoder.
        if (typeof chunk !== "string" || !this._decoder) {
          chunk = streamBytes(chunk, enc);
        } else if (normEnc(enc) !== this._encoding) {
          chunk = Buffer.from(chunk, enc).toString(this._encoding);
        }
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
      if (size !== undefined && !Number.isInteger(size)) size = parseInt(size, 10);
      if (size > this.readableHighWaterMark) {
        if (size > 0x40000000) throw Object.assign(new RangeError(
          'The value of "size" is out of range. It must be <= 1GiB. Received ' + size), {code:"ERR_OUT_OF_RANGE"});
        this.readableHighWaterMark = 2 ** Math.ceil(Math.log2(size));
      }
      if (!this.readableLength || size <= 0) {
        this._requestRead();
        return null;
      }
      if (this.readableObjectMode) {
        this.readableLength--;
        this._didRead = true;
        this._schedule(false);
        return this._chunks.shift();
      }
      if (size > this.readableLength && !this._eof) {
        this._requestRead();
        return null;
      }
      // Without a size Node 26 reads one binary chunk or all buffered text.
      const first = this._chunks[0];
      const n = size === undefined || Number.isNaN(size)
        ? (this._decoder && !this.readableFlowing ? this.readableLength : first.length)
        : Math.min(size, this.readableLength);
      let data;
      if (this._decoder && n === this.readableLength) {
        data = this._chunks.join("");
        this._chunks.length = 0;
      } else if (n === first.length) data = this._chunks.shift();
      else if (n < first.length) {
        data = first.slice(0, n);
        this._chunks[0] = first.slice(n);
      } else {
        let count = 0, remaining = n;
        while (remaining && remaining >= this._chunks[count].length) remaining -= this._chunks[count++].length;
        const parts = this._chunks.splice(0, count);
        if (remaining) {
          parts.push(this._chunks[0].slice(0, remaining));
          this._chunks[0] = this._chunks[0].slice(remaining);
        }
        data = this._decoder ? parts.join("") : Buffer.concat(parts, n);
      }
      this.readableLength -= n;
      this._didRead = true;
      this._schedule(false);
      return data;
    }
    _close(err) {
      this.destroyed = true;
      this.readable = false;
      closeStream(this,err);
    }
    destroy(err) {
      if (this.destroyed) return this;
      this._chunks.length = this.readableLength = 0;
      this.errored = err ?? null;
      this._close(err);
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
  }
  function Readable(options) {
    if (!new.target && this instanceof Readable) { initEmitter(this); initReadable(this, options); return this; }
    return Reflect.construct(ReadableImpl, [options], new.target || Readable);
  }
  Object.setPrototypeOf(Readable, Stream);
  Readable.prototype = ReadableImpl.prototype;
  Object.defineProperty(Readable.prototype, "constructor", {value:Readable});
  // @ref LLP 0019.003#41-file-io — serialize writes and account for the in-flight chunk.
  function writeEncoding(enc) {
    if (Buffer.isEncoding(enc)) return enc.toLowerCase();
    const name = typeof enc === "string" ? enc : modules["node:util"].inspect(enc);
    throw Object.assign(new TypeError("Unknown encoding: " + name), {code:"ERR_UNKNOWN_ENCODING"});
  }
  function writeEntry({chunk, enc, cb}) {
    return {chunk, encoding:enc, callback:cb};
  }
  function nextWrite(stream) {
    const queue = stream._writes;
    if (!queue.length || !stream._writev || (queue.length === 1 && stream._write)) {
      return queue.shift();
    }
    // A sink may mutate its vector. Hold callbacks and byte counts separately.
    const batch = queue.splice(0);
    const vector = batch.map(writeEntry);
    vector.allBuffers = batch.every(entry => entry.enc === "buffer");
    return {
      vector,
      len:batch.reduce((n, entry) => n + entry.len, 0),
      cb(err) { for (const entry of batch) if (entry.cb) entry.cb(err); },
    };
  }
  function initWritable(s, opts = {}) {
    s._writes = [];
    s.writableLength = s.writableCorked = 0;
    s.writableObjectMode = !!opts.objectMode || (s instanceof Duplex && !!opts.writableObjectMode);
    s.writableHighWaterMark = waterMark(s, opts, "writable", s.writableObjectMode);
    s.writableEnded = s.writableFinished = s.writableNeedDrain = false;
    s._writeErrorEmitted = false;
    s.closed = s.destroyed = false;
    s.errored = null;
    s._defaultEncoding = opts.defaultEncoding == null ? "utf8" : writeEncoding(opts.defaultEncoding);
    s._decodeStrings = opts.decodeStrings !== false;
    s._autoDestroy = opts.autoDestroy !== false;
    s._emitClose = opts.emitClose !== false;
    if (opts.write) s._write = opts.write;
    if (opts.writev) s._writev = opts.writev;
    if (opts.final) s._final = opts.final;
    if (opts.destroy) s._destroy = opts.destroy;
  }
  function closeStream(s, err) {
    if (s._closingStream || s.closed) return;
    s._closingStream = true;
    const finish = error => proc.nextTick(() => {
      if (s.closed) return;
      s.closed = true;
      if (error) { s._writeErrorEmitted = true; s.emit("error", error); }
      if (s._emitClose) s.emit("close");
    });
    if (s._destroy) s._destroy(err ?? null, finish);
    else finish(err);
  }
  class WritableImpl extends Stream {
    get _writableState() { return writableState(this); }
    get writableBuffer() { return this._writes.map(writeEntry); }
    get writableFinished() { return !!this._writableFinished; }
    set writableFinished(value) { this._writableFinished = value; }
    constructor(opts) { super(); initWritable(this, opts); }
    get writable() { return !this.destroyed && !this.writableEnded && !this.errored; }
    get writableAborted() { return !!(this.destroyed || this.errored) && !this.writableFinished; }
    _destroy(err, done) { done(err); }
    setDefaultEncoding(enc) {
      this._defaultEncoding = writeEncoding(enc);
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
      if (chunk === null)
        throw Object.assign(new TypeError("May not write null values to stream"), {code:"ERR_STREAM_NULL_VALUES"});
      if (!this.writableObjectMode && typeof chunk !== "string" && !ArrayBuffer.isView(chunk))
        throw Object.assign(new TypeError("Invalid stream chunk"), {code:"ERR_INVALID_ARG_TYPE"});
      enc ||= this._defaultEncoding;
      if ((enc !== "buffer" || typeof chunk === "string") && !Buffer.isEncoding(enc)) writeEncoding(enc);
      if (!this.writableObjectMode && (this._decodeStrings || typeof chunk !== "string")) {
        chunk = streamBytes(chunk, enc);
        enc = "buffer";
      }
      const len = this.writableObjectMode ? 1 : chunk.length;
      this._writes.push({chunk, enc, cb, len});
      this.writableLength += len;
      if (this.writableLength >= this.writableHighWaterMark) this.writableNeedDrain = true;
      this._pumpWrites();
      return !this.writableNeedDrain && !this.destroyed && !this.errored;
    }
    _pumpWrites() {
      if (this._writing || this._opening || this.destroyed || this.writableCorked || this.writableFinished) return;
      const item = nextWrite(this);
      if (!item && !this.writableEnded) return;
      this._writing = true;
      let sync = true;
      const notify = err => {
        if (!err && !this.writableLength && this.writableNeedDrain && this.writable) {
          this.writableNeedDrain = false;
          this.emit("drain");
        }
        if (item.cb) item.cb(err ?? null);
      };
      const complete = err => {
        if (item) {
          this.writableLength -= item.len;
          notify(err);
        }
        this._writing = false;
        if (this.destroyed) return closeStream(this, this.errored || err);
        if (err) return this.destroy(err);
        if (item) return this._pumpWrites();
        this.writableNeedDrain = false;
        this.writableFinished = true;
        this.emit("finish");
        if (this._autoDestroy && !this.readable) this.destroy();
      };
      let called = false;
      const done = err => {
        if (called) return this.destroy(Object.assign(new Error("Callback called multiple times"), {code:"ERR_MULTIPLE_CALLBACK"}));
        called = true;
        if (err) this.errored = err;
        if (!item && !err && !this.destroyed) this.emit("prefinish");
        if (!sync) return complete(err);
        if (!item || err) return proc.nextTick(complete, err);
        // A synchronous sink can accept another write immediately.
        // User callbacks still run after write() returns.
        this.writableLength -= item.len;
        this._writing = false;
        if (item.cb || this.writableNeedDrain) proc.nextTick(notify);
        if (this._writes.length || this.writableEnded) proc.nextTick(() => this._pumpWrites());
      };
      if (item?.vector) this._writev(item.vector, done);
      else if (item) {
        if (!this._write)
          throw Object.assign(new Error("The _write() method is not implemented"), {code:"ERR_METHOD_NOT_IMPLEMENTED"});
        this._write(item.chunk, item.enc, done);
      }
      else if (this instanceof Transform) this._finishTransform(done);
      else if (this._final) { try { this._final(done); } catch (e) { done(e); } }
      else done();
      sync = false;
    }
    end(chunk, enc, cb) {
      if (typeof chunk === "function") { cb = chunk; chunk = undefined; }
      else if (typeof enc === "function") { cb = enc; enc = undefined; }
      if (chunk != null) this.write(chunk, enc);
      if (cb) {
        if (this.writableFinished) {
          proc.nextTick(cb, Object.assign(new Error("Cannot call end after a stream was finished"), {code:"ERR_STREAM_ALREADY_FINISHED"}));
        }
        else {
          const complete = err => { this.off("error", complete).off("finish", complete); cb(err ?? null); };
          this.prependOnceListener("finish", complete).once("error", complete);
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
      if (!this._writing || !this._waitForWrite) closeStream(this, err);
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
    get writable() { return this._canWrite && !this.destroyed && !this.writableEnded && !this.errored; }
    set writable(value) { this._canWrite = value; }
    get _writableState() { return writableState(this); }
    get writableBuffer() { return this._writes.map(writeEntry); }
  }
  // @ref LLP 0019.003#41-file-io — share the writable queue. A consumer
  // can replace _write even on an already constructed PassThrough.
  for (const method of ["write","end","cork","uncork","setDefaultEncoding","_pumpWrites","writableAborted"])
    Object.defineProperty(Duplex.prototype, method, Object.getOwnPropertyDescriptor(Writable.prototype, method));

  class TransformImpl extends Duplex {
    constructor(opts = {}) {
      super(opts);
      if (opts.transform) this._transform = opts.transform;
      if (opts.flush) this._flush = opts.flush;
    }
    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this.readable = false;
      this._chunks.length = this.readableLength = 0;
      this.errored = err ?? null;
      closeStream(this, this.errored);
      return this;
    }
    async [Symbol.asyncDispose]() {
      if (this.closed) return;
      const closed = new Promise(resolve => this.once("close", resolve));
      const abort = Object.assign(new Error("The operation was aborted"), {name:"AbortError",code:"ABORT_ERR"});
      const onError = e => { if (e !== abort) this.errored = e; };
      this.on("error", onError);
      this.destroy(this.readableEnded ? null : abort);
      await closed;
      this.off("error", onError);
      if (this.errored && this.errored !== abort) throw this.errored;
    }
    _transform(chunk, enc, done) {
      throw Object.assign(new Error("The _transform() method is not implemented"), {code:"ERR_METHOD_NOT_IMPLEMENTED"});
    }
    push(chunk, enc) {
      if (chunk != null && this.readableFlowing && !this.readableLength && !this.destroyed && !this._eof && !this._decoder) {
        if (!this.readableObjectMode) chunk = streamBytes(chunk, enc);
        if (this.readableObjectMode || chunk.length) {
          this._didRead = true;
          this.emit("data", chunk);
        }
        return !this._paused;
      }
      return super.push(chunk, enc);
    }
    _write(chunk, enc, done) {
      const before = this.readableLength;
      let called = false;
      this._transform(chunk, enc, (err, out) => {
        if (called) return this.destroy(Object.assign(new Error("Callback called multiple times"), {code:"ERR_MULTIPLE_CALLBACK"}));
        called = true;
        if (err) return done(err);
        if (out != null) this.push(out);
        if (!this.writableEnded && this.readableLength > before && this.readableLength >= this.readableHighWaterMark)
          this._transformDone = done;
        else done();
      });
    }
    _finishTransform(done) {
      const finish = (err, out) => {
        if (err) return done(err);
        if (out != null) this.push(out);
        done();
        this.push(null);
      };
      const flush = err => err || !this._flush ? finish(err) : this._flush(finish);
      if (this._final) this._final(flush);
      else flush();
    }
  }
  function Transform(opts) {
    if (!new.target && this instanceof Transform) {
      opts ??= {};
      Readable.call(this, opts);
      initWritable(this, opts);
      this._canWrite = opts.writable !== false;
      if (opts.transform) this._transform = opts.transform;
      if (opts.flush) this._flush = opts.flush;
      return this;
    }
    return Reflect.construct(TransformImpl, [opts], new.target || Transform);
  }
  Object.setPrototypeOf(Transform, Duplex);
  Transform.prototype = TransformImpl.prototype;
  Object.defineProperty(Transform.prototype, "constructor", {value:Transform});
  function PassThrough(opts) {
    return Reflect.construct(TransformImpl, [opts], new.target || PassThrough);
  }
  Object.setPrototypeOf(PassThrough, Transform);
  PassThrough.prototype = Object.create(Transform.prototype, {
    constructor: {value:PassThrough, configurable:true, writable:true},
    _transform: {value(chunk, enc, done) { done(null, chunk); }, configurable:true, writable:true},
  });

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
    const callback = turn(fn);
    const run = handle._ctx.captureCallback?.(callback,type,repeat) || callback;
    const id = host.timerSchedule(ms, repeat);
    const timer = new TimeoutHandle(id, repeat);
    timerCallbacks.set(id, { fn:run, args, repeat, timer, cleanup:run !== callback ? run.destroy : undefined });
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

  // @ref LLP 0019.003#4-scheduling — an end listener alone never requests input.
  let stdinRefed = true;
  function syncStdinRef() {
    host.stdinSetRef(stdinRefed && stdinStream._reading && !stdinStream._paused && !stdinStream.destroyed);
  }
  const stdinStream = new Readable({read() {
    host.stdinStart();
    syncStdinRef();
  }});
  stdinStream.fd = 0;
  stdinStream.isTTY = host.isTty(0);
  for (const method of ["pause", "resume", "destroy"]) {
    stdinStream[method] = function (...args) {
      const result = Readable.prototype[method].apply(this, args);
      syncStdinRef();
      return result;
    };
  }
  stdinStream.ref = function () { stdinRefed = true; syncStdinRef(); return this; };
  stdinStream.unref = function () { stdinRefed = false; syncStdinRef(); return this; };
  stdinStream.isRaw = false;
  stdinStream.setRawMode = function (mode) {
    this.isRaw = !!host.stdinSetRawMode(!!mode);
    return this;
  };

  const ttySz = host.ttySize();
  const stdoutStream = new Writable();
  stdoutStream.fd = 1;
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
  stderrStream.fd = 2;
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
    // @ref LLP 0019.003#46-test-runner — report a thrown assertion while
    // the originating async context is still active, as for timers.
    const callback = turn(fn);
    ticks.push({ fn:handle._ctx.captureCallback?.(callback,"TickObject") || callback, args });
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
      if (!handle._ctx.silenceWarnings && proc.env.NODE_NO_WARNINGS !== "1") {
        const prefix = warning.code ? "[" + warning.code + "] " : "";
        stderrStream.write(prefix + warning.name + ": " + warning.message + "\n");
      }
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
    stdinStream.push(new Buffer(raw.buffer, raw.byteOffset, raw.byteLength));
    syncStdinRef();
  }
  function onStdinEof() {
    stdinStream.push(null);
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
    handle._ctx.refreshTerminals?.();
    stdinRefed = true;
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
  function uncaught(err) {
    if (!standalone) throw err;
    proc.emit("uncaughtExceptionMonitor", err, "uncaughtException");
    if (!proc.emit("uncaughtException", err, "uncaughtException")) throw err;
  }
  function turn(fn) {
    if (!standalone) return fn;
    return function (...args) {
      try { return Reflect.apply(fn,this,args); }
      catch (err) { uncaught(err); }
    };
  }
  const handle = {
    onTimer, onStdinChunk:turn(onStdinChunk), onStdinEof:turn(onStdinEof),
    onChildEvent:turn(onChildEvent), onSignal:turn(onSignal), onBeforeExit, onExit,
    refreshRuntime, getExitCode, drainTicks,
    _ctx: {
      Buffer, EventEmitter, Stream, Readable, Writable, proc, normEnc, turn,
      getOsInfo: () => osInfo, activeChildren, modules,
      // @ref LLP 0019.003#32-binary-data — ask the view itself without reading a user tag or constructor.
      viewType: Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype),Symbol.toStringTag).get,
    },
  };
  globalThis.__ibex_cli_handle = handle;
  return handle;
}
