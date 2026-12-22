// Core Tier 1 CLI shim: streams, process and runtime event dispatcher.
export function init(host, standalone, buffers, createEvents) {
  const { bufferMod, normEnc, toUtf8Bytes } = buffers;
  const { Buffer } = bufferMod;
  const { EventEmitter, iterateEvents } = createEvents(() => handle._ctx);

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
    if (options === defaults) return getDefaultHighWaterMark(objectMode);
    const key = stream instanceof Duplex && options.highWaterMark == null ? side + "HighWaterMark" : "highWaterMark";
    const n = options[key] ?? getDefaultHighWaterMark(objectMode);
    if (!Number.isInteger(n) || n < 0)
      throw Object.assign(new TypeError("The property 'options." + key + "' is invalid. Received " +
        modules["node:util"].inspect(n)), {code:"ERR_INVALID_ARG_VALUE"});
    return n;
  }
  function Stream(options) { EventEmitter.call(this,options); }
  Object.setPrototypeOf(Stream.prototype, EventEmitter.prototype);
  Object.setPrototypeOf(Stream, EventEmitter);
  Stream.Stream = Stream;
  // Node reserves the hot stream event names before user registrations.
  function streamEventNames() {
    const keys = EventEmitter.prototype.eventNames.call(this);
    const reserved = ["close","error"];
    if (this instanceof Writable) reserved.push("prefinish","finish","drain");
    if (this instanceof Readable) reserved.push("data","end","readable");
    return reserved.filter(k => keys.includes(k)).concat(keys.filter(k => !reserved.includes(k)));
  }
  function rejectedListener(err) { this.destroy(err); }
  // @ref LLP 0019.003#51-duplex-tcp — expose live queue state to older stream consumers.
  function writableState(s) {
    return s._writeView ??= {
      get objectMode() { return s.writableObjectMode; },
      get constructed() { return !s._constructing; },
      get corked() { return s.writableCorked; },
      get writing() { return !!s._writingItem; },
      get prefinished() { return !!s._prefinished; },
      get finalCalled() { return !!s._finalCalled; },
      get length() { return s.writableLength; },
      get highWaterMark() { return s.writableHighWaterMark; },
      set highWaterMark(value) { s.writableHighWaterMark = value; },
      get ended() { return s.writableEnded; },
      set ended(value) { s.writableEnded = !!value; },
      get ending() { return s.writableEnded; },
      get errored() { return s.errored; },
      get destroyed() { return s.destroyed; },
      get bufferedRequestCount() { return s._writes.length; },
      getBuffer() { return s._writes.map(writeEntry); },
      get finished() { return s.writableFinished; },
      get needDrain() { return s.writableNeedDrain; },
      get errorEmitted() { return !!s._writeErrorEmitted; },
      // @ref LLP 0019.003#47-node-and-web-streams — split2 clears this flag in _destroy.
      set errorEmitted(value) { s._writeErrorEmitted = !!value; },
    };
  }
  // @ref LLP 0019.003#47-node-and-web-streams — use the bytes of a view, including its offset.
  function streamBytes(chunk, enc) {
    if (typeof chunk === "string") return Buffer.from(chunk, enc);
    if (Buffer.isBuffer(chunk)) return chunk;
    if (ArrayBuffer.isView(chunk)) return Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    throw handle._ctx.argumentTypeError("chunk","string or an instance of Buffer, TypedArray, or DataView",chunk);
  }
  function multipleCallback() {
    return Object.assign(new Error("Callback called multiple times"), {code:"ERR_MULTIPLE_CALLBACK"});
  }
  function streamFailure(s, err) {
    s.errored ??= err;
    if (s._autoDestroy ?? s._readAutoDestroy) s.destroy(err);
    else if (!s._writeErrorEmitted) {
      s._writeErrorEmitted = true;
      s.emit("error",err);
    }
  }
  // @ref LLP 0019.003#47-node-and-web-streams — construct once for
  // both halves. A destroy requested during setup must still release
  // the resource the setup callback eventually hands back.
  function constructStream(s, opts) {
    if (opts.construct) s._construct = opts.construct;
    if (!s._construct || s._constructing) return;
    s._constructing = true;
    proc.nextTick(() => {
      let called = false;
      const done = err => {
        if (called) return streamFailure(s,err || multipleCallback());
        called = true;
        proc.nextTick(() => {
          s._constructing = false;
          if (s.destroyed) return closeStream(s,s.errored || err);
          if (err) {
            if (s._writes && !s._autoDestroy) { s.errored = err; cancelWrites(s); }
            return streamFailure(s,err);
          }
          if (s._writes) s._pumpWrites();
          if (s._readPending && !s.destroyed) {
            s._readPending = false;
            s.read(0);
            s._flowReadable();
          }
        });
      };
      try { s._construct(done); } catch (error) { done(error); }
    });
  }
  // @ref LLP 0019.003#47-node-and-web-streams — the public constructors
  // initialize their actual receiver, including legacy .call subclasses.
  // Missing options have no inherited hooks. Never pass this object to user code.
  const defaults = Object.create(null);
  const readBuffer = Symbol("readableBuffer");
  function setupReadable(s, options) {
    Stream.call(s,options);
    initReadable(s,options ?? defaults);
  }
  function initReadable(s, options) {
    s._readEncoding = options.defaultEncoding == null ? "utf8" : writeEncoding(options.defaultEncoding);
    s._syncRead = !(s instanceof Transform);
    s._encoding = null;
    s._ended = s._paused = s.destroyed = s.closed = false;
    s._readAutoDestroy = options.autoDestroy !== false;
    s._emitClose = options.emitClose !== false;
    if (options.destroy) s._destroy = options.destroy;
    s.errored = null;
    s.readable = true;
    s.readableEnded = false;
    s.readableFlowing = null;
    s.readableLength = 0;
    s._readObjectMode = !!options.objectMode || (s instanceof Duplex && !!options.readableObjectMode);
    s.readableHighWaterMark = waterMark(s, options, "readable", s.readableObjectMode);
    s[readBuffer] = [];
    if (options.read) s._read = options.read;
    if (options.encoding) s.setEncoding(options.encoding);
    constructStream(s,options);
    if (options.signal !== undefined && !(s instanceof Duplex))
      modules["node:stream"].addAbortSignal(options.signal,s);
  }
  class ReadableImpl extends Stream {
    get readableEnded() { return !!this._readableEnded; }
    set readableEnded(value) { this._readableEnded = value; }
    get destroyed() { return !!this._destroyed; }
    set destroyed(value) { this._destroyed = value; }
    get readableBuffer() { return this[readBuffer]; }
    get readableObjectMode() { return this._readObjectMode; }
    get readableEncoding() { return this._encoding; }
    get readableDidRead() { return !!this._didRead; }
    get readableAborted() { return !!(this.destroyed || this.errored) && !this.readableEnded; }
    get _readableState() {
      const s = this;
      return this._readView ??= {
        get objectMode() { return s.readableObjectMode; },
        get constructed() { return !s._constructing; },
        get flowing() { return s.readableFlowing; },
        get encoding() { return s._encoding; },
        get defaultEncoding() { return s._readEncoding; },
        get reading() { return !!s._reading; },
        get sync() { return s._syncRead; },
        get readingMore() { return !!s._readingMore; },
        get readableListening() { return !!s._readableListening; },
        get needReadable() { return !!s._needReadable; },
        get emittedReadable() { return !!s._emittedReadable; },
        get resumeScheduled() { return !!s._resumeScheduled; },
        get pipes() { return s._pipes ??= []; },
        get pipesCount() { return s._pipes?.length ?? 0; },
        get awaitDrainWriters() {
          if (s._pipes?.length > 1) return s._waitingWriters;
          return s._waitingWriters?.size ? s._pipes[0] : null;
        },
        // @ref LLP 0019.003#47-node-and-web-streams — clients may begin
        // collecting a body after some chunks have already arrived.
        get buffer() { return s[readBuffer]; },
        get bufferIndex() { return 0; },
        get destroyed() { return s.destroyed; },
        get errored() { return s.errored ?? null; },
        get closeEmitted() { return !!s._closeEmitted; },
        get endEmitted() { return s.readableEnded; },
        get ended() { return !!s._eof; },
        get errorEmitted() { return !!s._writeErrorEmitted; },
        get length() { return s.readableLength; },
        get highWaterMark() { return s.readableHighWaterMark; },
      };
    }
    // @ref LLP 0019.003#52-http-client — buffer bytes until consumers attach and propagate read demand.
    setEncoding(enc) {
      if (enc) writeEncoding(enc);
      this._encoding = normEnc(enc);
      this._decoder = new modules["node:string_decoder"].StringDecoder(this._encoding);
      if (this[readBuffer].length) {
        let text = "";
        for (const chunk of this[readBuffer]) text += this._decoder.write(chunk);
        if (this._eof) text += this._decoder.end();
        this[readBuffer] = text ? [text] : [];
        this.readableLength = text.length;
      }
      return this;
    }
    // @ref LLP 0019.003#47-node-and-web-streams — a readable listener
    // takes control of the queue, even when data listeners are attached.
    on(name, fn) {
      super.on(name, fn);
      if (name === "data" && this.readableFlowing === null) this.resume();
      if (name === "readable" && !this.readableEnded && !this._readableListening) {
        this._readableListening = this._needReadable = true;
        this.readableFlowing = this._emittedReadable = false;
        if (this.readableLength) this._notifyReader();
        else if (!this._reading) proc.nextTick(() => this.read(0));
      }
      return this;
    }
    removeListener(name, fn) {
      super.off(name, fn);
      if (name === "readable") this._updateMode();
      return this;
    }
    removeAllListeners(name) {
      super.removeAllListeners(name);
      if (name === "readable" || name === undefined) this._updateMode();
      return this;
    }
    _updateMode() {
      // Defer the transition so removing and replacing a listener in
      // one turn never drains the queue between the two calls.
      if (!this._readableListening || this._modePending) return;
      this._modePending = true;
      proc.nextTick(() => {
        this._modePending = false;
        if (this.listenerCount("readable")) return;
        this._readableListening = false;
        if (this._resumeScheduled && !this._paused) this.readableFlowing = true;
        else if (this.listenerCount("data")) this.resume();
        else this.readableFlowing = null;
      });
    }
    pause() {
      if (this.destroyed) return this;
      this._paused = true;
      if (this.readableFlowing !== false) {
        this.readableFlowing = false;
        this.emit("pause");
      }
      return this;
    }
    isPaused() { return this._paused || this.readableFlowing === false; }
    resume() {
      if (this.destroyed) return this;
      this._paused = false;
      if (this.readableFlowing) return this;
      this.readableFlowing = !this._readableListening;
      if (!this._resumeScheduled) {
        this._resumeScheduled = true;
        streamTick(() => {
          if (!this._reading) this.read(0);
          this._resumeScheduled = false;
          this.emit("resume");
          this._flowReadable();
          if (this.readableFlowing && !this._reading) this.read(0);
        });
      }
      return this;
    }
    _flowReadable() {
      while (this.readableFlowing && this.read() !== null) {}
    }
    _notifyReader(immediate = false) {
      this._needReadable = false;
      if (!immediate && this._emittedReadable) return;
      this._emittedReadable = true;
      if (immediate) this._emitReadable();
      else streamTick(() => this._emitReadable());
    }
    _emitReadable() {
      if (this.destroyed || this.errored) return;
      if (this.readableLength || this._eof) {
        this.emit("readable");
        this._emittedReadable = false;
      }
      if (!this.readableFlowing && !this._eof && this.readableLength <= this.readableHighWaterMark)
        this._needReadable = true;
      this._flowReadable();
    }
    _scheduleEnd() {
      if (this.readableEnded || this._endScheduled) return;
      this._endScheduled = true;
      streamTick(() => {
        this._endScheduled = false;
        if (this.errored || this._closeEmitted || this.readableEnded || this.readableLength) return;
        this.readable = false;
        this._ended = this.readableEnded = true;
        this._onConsumed?.();
        this.emit("end");
        if (this.allowHalfOpen === false && this.writable)
          proc.nextTick(() => { if (this.writable) this.end(); });
        if (this._readAutoDestroy && (!this._canWrite || this.writableFinished)) this._close();
      });
    }
    _prefetch() {
      if (this._readingMore || this._reading || this._eof || this.destroyed) return;
      this._readingMore = true;
      proc.nextTick(() => {
        while (!this._reading && !this._eof && !this.destroyed && !this.errored &&
               (this.readableLength < this.readableHighWaterMark || (this.readableFlowing && !this.readableLength))) {
          const before = this.readableLength;
          this.read(0);
          if (this.readableLength === before) break;
        }
        this._readingMore = false;
      });
    }
    _read() {
      throw Object.assign(new Error("The _read() method is not implemented"), {code:"ERR_METHOD_NOT_IMPLEMENTED"});
    }
    _requestRead() {
      if (this.destroyed || this.errored || this._eof || this._reading) return;
      if (this._constructing) { this._readPending = true; return; }
      this._reading = this._syncRead = true;
      if (!this.readableLength) this._needReadable = true;
      try {
        if (this._pullBody) this._pullBody();
        else this._read(this.readableHighWaterMark);
      } catch (err) {
        this._reading = false;
        this._readFailure(err);
      } finally { this._syncRead = false; }
    }
    _addChunk(chunk, front) {
      if (this.readableFlowing && !this._syncRead && !this.readableLength && this.listenerCount("data")) {
        this._consume(chunk);
      } else {
        if (front) this[readBuffer].unshift(chunk);
        else this[readBuffer].push(chunk);
        this.readableLength += this.readableObjectMode ? 1 : chunk.length;
        if (front) this._afterUnshift();
        else if (this._needReadable) this._notifyReader();
      }
      this._prefetch();
    }
    push(chunk, enc) {
      this._reading = false;
      this._queuedStream = true;
      if (chunk === null && this.destroyed) {
        // An asynchronous EOF in _destroy can still end a flowing reader before close.
        this._eof = true;
        if (!this.closed && !this._syncRead && this.readableFlowing && !this.errored)
          this._scheduleEnd();
        return false;
      }
      if (this.destroyed || this.errored) return false;
      if (this._eof) {
        if (chunk !== null)
          this._readError("ERR_STREAM_PUSH_AFTER_EOF", "stream.push() after EOF");
        return false;
      }
      if (chunk === null) {
        const tail = this._decoder?.end();
        if (tail) {
          this[readBuffer].push(tail);
          this.readableLength += this.readableObjectMode ? 1 : tail.length;
        }
        this._eof = true;
        this._notifyReader(!this._syncRead);
        return false;
      }
      if (!this.readableObjectMode) {
        if (chunk === undefined) chunk = "";
        else if (typeof chunk !== "string" && !ArrayBuffer.isView(chunk)) return this._invalidChunk(chunk);
        else if (typeof chunk !== "string" || (enc || this._readEncoding) !== this._encoding)
          chunk = streamBytes(chunk, enc || this._readEncoding);
      }
      if (this._decoder && (this.readableObjectMode ? !enc : typeof chunk !== "string"))
        chunk = this._decoder.write(chunk);
      if (this.readableObjectMode || chunk.length) this._addChunk(chunk,false);
      else this._prefetch();
      return !this._eof && (!this.readableLength || this.readableLength < this.readableHighWaterMark);
    }
    _invalidChunk(chunk) {
      this._readFailure(handle._ctx.argumentTypeError("chunk","string or an instance of Buffer, TypedArray, or DataView",chunk));
      return false;
    }
    _readError(code, message) {
      this._readFailure(Object.assign(new Error(message), {code}));
    }
    _readFailure(err) {
      this.readable = false;
      streamFailure(this,err);
    }
    unshift(chunk, enc) {
      if (this.destroyed) return false;
      if (chunk === null) return this.push(null);
      if (this.readableEnded) {
        this._readError("ERR_STREAM_UNSHIFT_AFTER_END_EVENT", "stream.unshift() after end event");
        return false;
      }
      if (!this.readableObjectMode) {
        if (chunk === undefined) return !this._eof && this.readableLength < this.readableHighWaterMark;
        if (typeof chunk !== "string" && !ArrayBuffer.isView(chunk)) return this._invalidChunk(chunk);
        // A prepended view stays in bytes until consumed, even with a decoder.
        if (typeof chunk !== "string" || !this._decoder) {
          chunk = streamBytes(chunk, enc);
        } else if (normEnc(enc) !== this._encoding) {
          chunk = Buffer.from(chunk, enc).toString(this._encoding);
        }
      }
      if (this.readableObjectMode || chunk.length) this._addChunk(chunk,true);
      return !this._eof && (!this.readableLength || this.readableLength < this.readableHighWaterMark);
    }
    _afterUnshift() { if (this._needReadable) this._notifyReader(); }
    _consume(data) {
      if (this._writeErrorEmitted || this._closeEmitted) return data;
      this._didRead = true;
      // A manual read on a paused pipe still delivers the consumed
      // chunk to data listeners, including the connected writers.
      if (this.listenerCount("data")) {
        this._waitingWriters?.clear();
        this.emit("data",data);
      }
      return data;
    }
    _takeSize(size) {
      if (size <= 0 || !this.readableLength) return 0;
      if (this.readableObjectMode) return 1;
      if (size === undefined || Number.isNaN(size))
        return this._decoder && !this.readableFlowing ? this.readableLength : this[readBuffer][0].length;
      return size <= this.readableLength ? size : this._eof ? this.readableLength : 0;
    }
    read(size) {
      if (size !== undefined && !Number.isInteger(size)) size = parseInt(size, 10);
      if (size > this.readableHighWaterMark) {
        if (size > 0x40000000) throw Object.assign(new RangeError(
          'The value of "size" is out of range. It must be <= 1GiB. Received ' + size), {code:"ERR_OUT_OF_RANGE"});
        this.readableHighWaterMark = 2 ** Math.ceil(Math.log2(size));
      }
      if (size !== 0) this._emittedReadable = false;
      else if (this._needReadable && (this._eof ||
               (this.readableLength && this.readableLength >= this.readableHighWaterMark))) {
        if (this.readableLength) this._notifyReader();
        else this._scheduleEnd();
        return null;
      }
      // Pull before removing a chunk. A synchronous producer can add
      // more text to this very read, while binary chunks stay distinct.
      const ended = this._eof;
      let n = this._takeSize(size);
      if (!this._eof && (this._needReadable || !this.readableLength ||
          this.readableLength - n < this.readableHighWaterMark)) {
        this._requestRead();
        if (!this._reading) n = this._takeSize(size);
      }
      if (!n) {
        if (this._eof && !this.readableLength && (size !== 0 || ended)) this._scheduleEnd();
        else if (!this._eof && this.readableLength <= this.readableHighWaterMark) this._needReadable = true;
        return null;
      }
      this.readableLength -= n;
      if (!this.readableLength) {
        if (!this._eof) this._needReadable = true;
        else if (size !== n) this._scheduleEnd();
      }
      if (this.readableObjectMode) return this._consume(this[readBuffer].shift());
      const first = this[readBuffer][0];
      let data;
      if (this._decoder && !this.readableLength) {
        data = this[readBuffer].join("");
        this[readBuffer].length = 0;
      } else if (n === first.length) data = this[readBuffer].shift();
      else if (n < first.length) {
        data = first.slice(0, n);
        this[readBuffer][0] = first.slice(n);
      } else {
        let count = 0, remaining = n;
        while (remaining && remaining >= this[readBuffer][count].length) remaining -= this[readBuffer][count++].length;
        const parts = this[readBuffer].splice(0, count);
        if (remaining) {
          parts.push(this[readBuffer][0].slice(0, remaining));
          this[readBuffer][0] = this[readBuffer][0].slice(remaining);
        }
        data = this._decoder ? parts.join("") : Buffer.concat(parts, n);
      }
      return this._consume(data);
    }
    async [Symbol.asyncDispose]() {
      if (this.closed) return;
      const abort = Object.assign(new Error("The operation was aborted"), {name:"AbortError",code:"ABORT_ERR"});
      const completion = new Promise((resolve,reject) => {
        modules["node:stream"].finished(this,{cleanup:true},err => err && err !== abort ? reject(err) : resolve());
      });
      const done = (!(this instanceof Readable) || this.readableEnded) &&
        (!(this instanceof Writable) || this.writableFinished);
      if (!this.destroyed) this.destroy(done ? undefined : abort);
      return completion;
    }
    _close(err) {
      this.destroyed = true;
      this.readable = false;
      closeStream(this,err);
    }
    destroy(err, cb) {
      if (this.destroyed) {
        if (cb) cb();
        return this;
      }
      this.errored = err ?? null;
      if (cb) this._onDestroyed = cb;
      this._close(err);
      return this;
    }
    _undestroy() {
      this.destroyed = this.closed = this._closingStream = this._closeEmitted = false;
      this._writeErrorEmitted = false;
      this.errored = null;
      if (this instanceof Readable) {
        this.readable = true;
        this._eof = this._ended = this.readableEnded = false;
      }
      if (this instanceof Writable) {
        this.writableEnded = this.writableFinished = this._prefinished = this._finalCalled = false;
      }
    }
  }
  function Readable(options) {
    if (!new.target && !(this instanceof Readable)) return new Readable(options);
    setupReadable(this,options);
    return this;
  }
  Object.setPrototypeOf(Readable, Stream);
  Readable.prototype = ReadableImpl.prototype;
  Object.defineProperty(Readable.prototype,"addListener",Object.getOwnPropertyDescriptor(Readable.prototype,"on"));
  Object.defineProperty(Readable.prototype,"off",Object.getOwnPropertyDescriptor(Readable.prototype,"removeListener"));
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
    const entries = batch.map(writeEntry);
    const vector = entries.slice();
    vector.allBuffers = batch.every(entry => entry.enc === "buffer");
    return {
      vector,
      len:batch.reduce((n, entry) => n + entry.len, 0),
      cb(err) { for (const entry of entries) if (entry.callback) entry.callback(err); },
    };
  }
  function setupWritable(s, options) {
    Stream.call(s,options);
    initWritable(s,options ?? defaults);
  }
  function initWritable(s, opts) {
    s._writes = [];
    s.writableLength = s.writableCorked = 0;
    s._writeObjectMode = !!opts.objectMode || (s instanceof Duplex && !!opts.writableObjectMode);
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
    constructStream(s,opts);
    if (opts.signal !== undefined && !(s instanceof Duplex)) modules["node:stream"].addAbortSignal(opts.signal,s);
  }
  function closeStream(s, err) {
    if (s._constructing || s._closingStream || s.closed) return;
    s._closingStream = true;
    const finish = error => {
      if (s.closed) return;
      s.closed = true;
      if (error) s.errored ??= error;
      if (s._onDestroyed) {
        const cb = s._onDestroyed;
        s._onDestroyed = null;
        cb(error);
      }
      streamTick(() => {
        if (error && !s._writeErrorEmitted) {
          s._writeErrorEmitted = true;
          s.emit("error", error);
        }
        if (s._emitClose) {
          s._closeEmitted = true;
          s.emit("close");
        } else handle._ctx.silentClose?.(s);
      });
    };
    if (!s._destroy) return finish(err ?? null);
    try { s._destroy(err ?? null, finish); }
    catch (error) { finish(error); }
  }
  function destroyedError(method) {
    return Object.assign(new Error("Cannot call " + method + " after a stream was destroyed"), {code:"ERR_STREAM_DESTROYED"});
  }
  function finishCallbacks(s, err) {
    const callbacks = s._endCallbacks;
    s._endCallbacks = null;
    if (callbacks) for (let i = 0; i < callbacks.length; i++) callbacks[i](err);
  }
  function cancelWrites(s) {
    for (const {len,cb} of s._writes.splice(0)) {
      s.writableLength -= len;
      if (cb) cb(s.errored || destroyedError("write"));
    }
    if (s._endCallbacks) finishCallbacks(s,s.errored || destroyedError("end"));
  }
  function drain(s) {
    if (!s.writableLength && s.writableNeedDrain && s.writable) {
      s.writableNeedDrain = false;
      s.emit("drain");
    }
  }
  function afterWrite(s, group) {
    if (s._afterWrite === group) s._afterWrite = null;
    drain(s);
    const cb = group.callback;
    if (cb) for (let i = 0; i < group.count; i++) cb(null);
    if (!s._afterWrite && s._finishPending) {
      s._finishPending = false;
      proc.nextTick(finishWriter,s);
    }
  }
  function dispatchWrite(s,item) {
    s._writing = s._writingItem = true;
    let sync = true, called = false;
    const done = err => {
      if (called) return streamFailure(s,multipleCallback());
      called = true;
      s.writableLength -= item.len;
      s._writing = s._writingItem = false;
      if (err) {
        s.errored ??= err;
        if (sync) proc.nextTick(writeFailed,s,item,err);
        else writeFailed(s,item,err);
      } else if (sync) {
        // Repeated synchronous writes with a shared callback (notably
        // console output) retain one tick and a count, never the bytes.
        if (item.cb || s.writableNeedDrain) {
          const last = s._afterWrite;
          if (last && last.callback === item.cb) last.count++;
          else {
            s._afterWrite = {callback:item.cb,count:1};
            proc.nextTick(afterWrite,s,s._afterWrite);
          }
        }
        if (s.destroyed) proc.nextTick(cancelWrites,s);
      } else {
        if (s._writes.length) s._pumpWrites(true);
        drain(s);
        const cb = item.cb;
        if (cb) cb(null);
        if (s.destroyed) {
          cancelWrites(s);
          closeStream(s,s.errored);
        } else if (s.writableEnded) s._pumpWrites();
      }
    };
    if (item.vector) s._writev(item.vector,done);
    else {
      if (!s._write)
        throw Object.assign(new Error("The _write() method is not implemented"), {code:"ERR_METHOD_NOT_IMPLEMENTED"});
      s._write(item.chunk,item.enc,done);
    }
    sync = false;
  }
  function writeFailed(s,{cb},err) {
    if (cb) cb(err);
    cancelWrites(s);
    if (s.destroyed) closeStream(s,s.errored);
    else streamFailure(s,err);
  }
  function finishWriter(s) {
    // A successful _final commits finish even if a second callback
    // destroys the writer before this tick.
    if (!s._finalCalled && (s.destroyed || s.errored)) return;
    s.writableNeedDrain = false;
    s.writableFinished = true;
    finishCallbacks(s,null);
    s.emit("finish");
    if (s._autoDestroy && !s.readable) s.destroy();
  }
  function finalizeWriter(s) {
    s._writing = true;
    s._finalCalled = !!s._final || s instanceof Transform;
    let called = false;
    function done(err) {
      if (called) return streamFailure(s,multipleCallback());
      called = true;
      s._writing = false;
      if (s.destroyed) return closeStream(s,s.errored || err);
      if (err) {
        s.errored = err;
        proc.nextTick(() => { cancelWrites(s); streamFailure(s,err); });
        return;
      }
      s._prefinished = true;
      s.emit("prefinish");
      // With no _final hook the last pending write callback schedules
      // finish. A tick queued just after end() must still run first.
      if (!s._finalCalled && s._afterWrite) s._finishPending = true;
      else proc.nextTick(finishWriter,s);
    }
    try {
      if (s instanceof Transform) s._finishTransform(done);
      else if (s._final) s._final(done);
      else done();
    } catch (e) { if (called) throw e; done(e); }
  }
  class WritableImpl extends Stream {
    get writableObjectMode() { return this._writeObjectMode; }
    get _writableState() { return writableState(this); }
    get writableBuffer() { return this._writes.map(writeEntry); }
    get writableFinished() { return !!this._writableFinished; }
    set writableFinished(value) { this._writableFinished = value; }
    get writable() { return !this.destroyed && !this.writableEnded && !this.errored; }
    get writableAborted() { return !!(this.destroyed || this.errored) && !this.writableFinished; }
    _destroy(err, done) { done(err); }
    pipe() {
      streamFailure(this,Object.assign(new Error("Cannot pipe, not readable"),{code:"ERR_STREAM_CANNOT_PIPE"}));
    }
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
          : destroyedError("write");
        if (cb) proc.nextTick(cb, err);
        if (!this.destroyed) this.destroy(err);
        return false;
      }
      if (chunk === null)
        throw Object.assign(new TypeError("May not write null values to stream"), {code:"ERR_STREAM_NULL_VALUES"});
      const objects = this.writableObjectMode;
      if (!objects) enc ||= this._defaultEncoding;
      if (enc && enc !== "utf8" && (enc !== "buffer" || typeof chunk === "string") && !Buffer.isEncoding(enc)) writeEncoding(enc);
      if (!objects && (this._decodeStrings || typeof chunk !== "string")) {
        chunk = streamBytes(chunk, enc);
        enc = "buffer";
      }
      const len = objects ? 1 : chunk.length;
      this.writableLength += len;
      this._pumpWrites(false,{chunk, enc, cb, len});
      // A synchronous write may already have returned all capacity.
      const ready = !this.writableLength || this.writableLength < this.writableHighWaterMark;
      if (!ready) this.writableNeedDrain = true;
      return ready && !this.destroyed && !this.errored;
    }
    _pumpWrites(batchOnly = false, item) {
      if (this._writing || this._flushingWrites || this._constructing || this._opening ||
          this.destroyed || this.errored || this.writableCorked || this.writableFinished) {
        if (item) this._writes.push(item);
        return;
      }
      this._flushingWrites = true;
      try {
        if (item && (this._writes.length || this._writev && !this._write)) this._writes.push(item);
        else if (item) {
          dispatchWrite(this,item);
          if (this._writing) return;
        }
        // Drain synchronous completions iteratively, including reentrant writes.
        while (this._writes.length && !this.writableCorked && !this.destroyed && !this.errored) {
          dispatchWrite(this,nextWrite(this));
          if (this._writing) return;
        }
      } finally { this._flushingWrites = false; }
      if (!batchOnly && this.writableEnded && !this.destroyed && !this.errored &&
          !this._writes.length && !this._prefinished && !this._finalCalled) finalizeWriter(this);
    }
    end(chunk, enc, cb) {
      if (typeof chunk === "function") { cb = chunk; chunk = undefined; }
      else if (typeof enc === "function") { cb = enc; enc = undefined; }
      const wasDestroyed = this.destroyed;
      if (chunk != null) this.write(chunk, enc);
      if (cb) {
        if (this.writableFinished) {
          proc.nextTick(cb, Object.assign(new Error("Cannot call end after a stream was finished"), {code:"ERR_STREAM_ALREADY_FINISHED"}));
        }
        else if (wasDestroyed) proc.nextTick(cb,destroyedError("end"));
        else if (this.destroyed) proc.nextTick(cb,this.errored || destroyedError("end"));
        else (this._endCallbacks ??= []).push(cb);
      }
      this.writableEnded = true;
      this.writableCorked = 0;
      this._pumpWrites();
      return this;
    }
    destroy(err, cb) {
      if (this.destroyed) {
        if (cb) cb();
        return this;
      }
      this.destroyed = true;
      this.errored = err ?? null;
      if (cb) this._onDestroyed = cb;
      // An active write owns its callback. Fail queued writes and end()
      // in order once that write settles, including when close ran first.
      if (!this._writingItem && (this._writes.length || this._endCallbacks)) proc.nextTick(cancelWrites,this);
      if (!this._writing || !this._waitForWrite) closeStream(this, err);
      return this;
    }
  }
  function Writable(options) {
    if (!new.target && !(this instanceof Writable)) return new Writable(options);
    setupWritable(this,options);
    return this;
  }
  Object.setPrototypeOf(Writable, Stream);
  Writable.prototype = WritableImpl.prototype;
  for (const proto of [Readable.prototype,Writable.prototype]) {
    proto[EventEmitter.captureRejectionSymbol] = rejectedListener;
    proto.eventNames = streamEventNames;
  }
  Object.defineProperty(Writable.prototype, "constructor", {value:Writable});
  for (const key of ["destroyed","_undestroy",Symbol.asyncDispose])
    Object.defineProperty(Writable.prototype,key,Object.getOwnPropertyDescriptor(Readable.prototype,key));
  Object.defineProperty(Writable, Symbol.hasInstance, {
    value(value) {
      return Function.prototype[Symbol.hasInstance].call(this, value)
        || (this === Writable && value instanceof Duplex);
    },
  });
  // @ref LLP 0019.003#47-node-and-web-streams — initialize each half exactly once.
  function initDuplex(s, opts) {
    Stream.call(s,opts);
    opts ??= defaults;
    initReadable(s,opts);
    initWritable(s,opts);
    s.allowHalfOpen = opts.allowHalfOpen !== false;
    s._canWrite = opts.writable !== false;
    if (!s._canWrite) s.writableEnded = s.writableFinished = true;
    if (opts.readable === false) {
      s.readable = false;
      s._eof = s._ended = s.readableEnded = true;
    }
    if (opts.signal !== undefined) modules["node:stream"].addAbortSignal(opts.signal,s);
  }
  function Duplex(opts) {
    if (!new.target && !(this instanceof Duplex)) return new Duplex(opts);
    initDuplex(this,opts);
    return this;
  }
  class DuplexImpl extends Readable {
    destroy(err, cb) {
      this.readable = false;
      this[readBuffer].length = this.readableLength = 0;
      return Writable.prototype.destroy.call(this,err,cb);
    }
    get writable() { return this._canWrite && !this.destroyed && !this.writableEnded && !this.errored; }
    set writable(value) { this._canWrite = value; }
    get _writableState() { return writableState(this); }
    get writableBuffer() { return this._writes.map(writeEntry); }
  }
  Object.setPrototypeOf(Duplex, Readable);
  Duplex.prototype = DuplexImpl.prototype;
  Object.defineProperty(Duplex.prototype, "constructor", {value:Duplex});
  // @ref LLP 0019.003#41-file-io — share the writable queue. A consumer
  // can replace _write even on an already constructed PassThrough.
  for (const method of ["write","end","cork","uncork","setDefaultEncoding","_pumpWrites","writableAborted","writableFinished","writableObjectMode"])
    Object.defineProperty(Duplex.prototype, method, Object.getOwnPropertyDescriptor(Writable.prototype, method));

  class TransformImpl extends Duplex {
    _transform(chunk, enc, done) {
      throw Object.assign(new Error("The _transform() method is not implemented"), {code:"ERR_METHOD_NOT_IMPLEMENTED"});
    }
    _read() {
      const done = this._transformDone;
      this._transformDone = null;
      if (done) done();
    }
    _write(chunk, enc, done) {
      const before = this.readableLength;
      let called = false;
      this._transform(chunk, enc, (err, out) => {
        if (called) return streamFailure(this,multipleCallback());
        called = true;
        if (err) return done(err);
        if (out != null) this.push(out);
        if (this._eof) proc.nextTick(done);
        else if (!this.writableEnded && this.readableLength > before && this.readableLength >= this.readableHighWaterMark)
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
  function initTransform(s,opts) {
    initDuplex(s,opts);
    if (opts?.transform) s._transform = opts.transform;
    if (opts?.flush) s._flush = opts.flush;
    return s;
  }
  function Transform(opts) {
    if (!new.target && !(this instanceof Transform)) return new Transform(opts);
    return initTransform(this,opts);
  }
  Object.setPrototypeOf(Transform, Duplex);
  Transform.prototype = TransformImpl.prototype;
  Object.defineProperty(Transform.prototype, "constructor", {value:Transform});
  function PassThrough(opts) {
    if (!new.target && !(this instanceof PassThrough)) return new PassThrough(opts);
    return initTransform(this,opts);
  }
  Object.setPrototypeOf(PassThrough, Transform);
  PassThrough.prototype = Object.create(Transform.prototype, {
    constructor: {value:PassThrough, configurable:true, writable:true},
    _transform: {value(chunk, enc, done) { done(null, chunk); }, configurable:true, writable:true},
  });

  // --- process (with live streaming stdin, real TTY size, refreshed osInfo) ---
  // @ref LLP 0019#102-implemented--measured-results-2026-12-06-macos-arm64 — drive entries are private and environment names follow the runtime platform.
  // JS uppercasing merges distinct Windows names such as sharp S and SS.
  const asciiName = /^[\x00-\x7f]*$/;
  function envNamesEqual(a,b) {
    if (a === b) return true;
    if (a.length !== b.length) return false;
    if (asciiName.test(a) && asciiName.test(b)) return a.toUpperCase() === b.toUpperCase();
    return host.envNamesEqual(a,b);
  }
  const envKey = key => typeof key === "string" && osInfo.platform === "win32"
    ? Object.getOwnPropertyNames(envObj).find(k => envNamesEqual(k,key)) ?? key : key;
  function rememberDrive(key,value) {
    Object.defineProperty(envObj,envKey(key),{value,writable:true,configurable:true});
  }
  function expandDrivePath(path) {
    if (osInfo.platform !== "win32" || !/^[a-z]:(?![\\/])/i.test(path)) return path;
    // Keep active-drive names relative for VFS lookup. Windows resolves
    // them against the current directory when the disk operation runs.
    if (host.cwd().slice(0,2).toUpperCase() === path.slice(0,2).toUpperCase()) return path;
    const base = envObj[envKey("=" + path.slice(0,2))];
    return base ? base + (base.endsWith("\\") ? "" : "\\") + path.slice(2) : path;
  }
  const envObj = {};
  let warnedEnv = false;
  let osInfo = host.osInfo();
  // @ref LLP 0019.003#45-worker-threads — keep one proxy even after sharing.
  function putEnv(target, key, value) {
    if (typeof value !== "string" && typeof value !== "number" && typeof value !== "boolean" &&
        !warnedEnv && handle._ctx.pendingDeprecation) {
      warnedEnv = true;
      proc.emitWarning("Assigning any value other than a string, number, or boolean to a " +
        "process.env property is deprecated. Please make sure to convert the value " +
        "to a string before setting process.env with it.", "DeprecationWarning","DEP0104");
    }
    if (typeof key === "symbol" || typeof value === "symbol")
      throw new TypeError("Cannot convert a Symbol value to a string");
    const name = envKey(String(key).split("\0", 1)[0]);
    if (name && !name.includes("=")) {
      const text = String(value).split("\0", 1)[0];
      if (name === "TZ" && standalone) host.setTimeZone(text, !!envHandler.write);
      if (envHandler.write) envHandler.write(name,text);
      else Object.defineProperty(target,name,{value:text,writable:true,configurable:true,enumerable:true});
    }
    return true;
  }
  const envHandler = {__proto__:null, set:putEnv, preventExtensions() { return false; },
    clearLocal() { for (const key of Object.getOwnPropertyNames(envObj)) delete envObj[key]; },
    get(target,key) {return Reflect.get(target,envKey(key));},
    has(target,key) {return Reflect.has(target,envKey(key));},
    getOwnPropertyDescriptor(target,key) {return Reflect.getOwnPropertyDescriptor(target,envKey(key));},
    deleteProperty(target, key) {
      if (key === "TZ") host.setTimeZone(undefined, !!envHandler.write);
      if (envHandler.write) {
        if (typeof key === "string") envHandler.write(key);
        return true;
      }
      return Reflect.deleteProperty(target, envKey(key));
    },
    defineProperty(target, key, descriptor) {
      if (!descriptor.configurable || !descriptor.writable || !descriptor.enumerable || !("value" in descriptor)) {
        const message = "get" in descriptor || "set" in descriptor
          ? "'process.env' does not accept an accessor(getter/setter) descriptor"
          : "'process.env' only accepts a configurable, writable, and enumerable data descriptor";
        throw Object.assign(new TypeError(message),{code:"ERR_INVALID_OBJECT_DEFINE_PROPERTY"});
      }
      return putEnv(target,key,descriptor.value);
    },
  };
  if (osInfo.restricted) envHandler.get = (target,key) => {
    if (typeof key === "string" && !Object.hasOwn(target,key)) host.getEnvPairs(key);
    return Reflect.get(target,key);
  };
  const environment = standalone ? new Proxy(envObj, envHandler) : envObj;
  function loadEnv() {
    envHandler.clearLocal();
    const pairs = host.getEnvPairs();
    for (let i = 0; i < pairs.length; i += 2) {
      const key = envKey(pairs[i]);
      if (osInfo.platform === "win32" && key.startsWith("=")) {rememberDrive(key,pairs[i+1]);continue;}
      if (key in Object.prototype) putEnv(envObj, key, pairs[i+1]);
      else envObj[key] = pairs[i+1];
    }
    if (standalone) host.setTimeZone(envObj.TZ);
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
  // Legacy Stream.pipe consults this flag before ending its destination.
  stdoutStream._isStdio = stderrStream._isStdio = true;
  stdoutStream.readable = stderrStream.readable = false;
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
    s.addListener = s.on;
    s.removeListener = s.off;
    s.removeAllListeners = function (type) { oRm(type); if (type === undefined || type === "resize") syncSigwinchWatch(); return this; };
  }
  const origProcOn = proc.on.bind(proc);
  const origProcPrepend = proc.prependListener.bind(proc);
  const origProcOff = proc.off.bind(proc);
  const origProcRemoveAll = proc.removeAllListeners.bind(proc);
  proc.on = function (type, fn) {
    origProcOn(type, fn);
    if (type === "SIGINT" || type === "SIGTERM" || type === "SIGBREAK") host.signalWatch(type, true);
    else if (type === "SIGWINCH") syncSigwinchWatch();
    return this;
  };
  proc.prependListener = function (type, fn) {
    origProcPrepend(type, fn);
    if (type === "SIGINT" || type === "SIGTERM" || type === "SIGBREAK") host.signalWatch(type, true);
    else if (type === "SIGWINCH") syncSigwinchWatch();
    return this;
  };
  proc.off = function (type, fn) {
    origProcOff(type, fn);
    if ((type === "SIGINT" || type === "SIGTERM" || type === "SIGBREAK") && proc.listenerCount(type) === 0) host.signalWatch(type, false);
    else if (type === "SIGWINCH") syncSigwinchWatch();
    return this;
  };
  proc.addListener = proc.on;
  proc.removeListener = proc.off;
  proc.removeAllListeners = function (type) {
    origProcRemoveAll(type);
    if (type === undefined || type === "SIGINT") host.signalWatch("SIGINT", false);
    if (type === undefined || type === "SIGBREAK") host.signalWatch("SIGBREAK", false);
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
    try {
      host.chdir(expandDrivePath(dir));
      if (osInfo.platform === "win32") {
        const cwd = host.cwd();
        if (/^[a-z]:/i.test(cwd)) rememberDrive("=" + cwd.slice(0,2),cwd);
      }
    }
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
    if (exiting) return;
    // @ref LLP 0019.003#46-test-runner — report a thrown assertion while
    // the originating async context is still active, as for timers.
    // @ref LLP 0019.003#4-scheduling — untracked ticks share the drain's
    // error boundary. Captured tasks report throws inside their own context.
    const captured = handle._ctx.captureTick?.(fn,args);
    if (captured) ticks.push(captured);
    else if (standalone && !args.length) ticks.push(fn);
    else ticks.push({fn,args});
  };
  const applyTick = Reflect.apply;
  const builtinTick = proc.nextTick;
  // @ref LLP 0019.003#4-scheduling — internal stream callbacks have no
  // arguments. Keep every tick in the same FIFO, including when the app
  // replaces nextTick or enables context tracking in a stream listener.
  function streamTick(fn) {
    const enqueue = proc.nextTick;
    if (enqueue === builtinTick && standalone && !exiting) {
      ticks.push(handle._ctx.captureTick?.(fn,[]) || fn);
    } else Reflect.apply(enqueue,proc,[fn]);
  }
  function drainTicks(afterJobs = false) {
    // Destroy hooks can themselves schedule ticks and microtasks.
    if (!ticks.length && !(afterJobs && handle._ctx.flushAsyncDestroy?.())) return false;
    while (ticks.length !== 0) {
      const batch = ticks;
      ticks = [];
      for (let i = 0; i < batch.length; i++) {
        const tick = batch[i];
        if (typeof tick === "function") {
          try { tick(); } catch (err) { uncaught(err); }
        } else {
          const fn = tick.fn;
          if (!tick.args) fn();
          else if (!standalone) fn(...tick.args);
          else {
            try { applyTick(fn,undefined,tick.args); }
            catch (err) { uncaught(err); }
          }
        }
      }
    }
    return true;
  }
  globalThis.__ibex_drain_ticks = drainTicks;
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
  function onStdinChunk(raw) {
    stdinStream.push(Buffer.from(raw.buffer, raw.byteOffset, raw.byteLength));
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
  Object.defineProperty(proc,"_exiting",{
    enumerable:true, configurable:true,
    get() { return exiting; },
    set(value) { exiting = !!value; },
  });
  function onExit(code) {
    if (exiting) return;
    exiting = true;
    // @ref LLP 0019.003#4-scheduling — beforeExit can still schedule
    // work that settles a main or worker entry. Only final idle decides.
    if (waitingForEntry && proc.exitCode === undefined) code = proc.exitCode = 13;
    proc.emit("exit", code);
  }
  function refreshRuntime() {
    handle._ctx.restoreContext?.();
    osInfo = host.osInfo();
    refreshProcess();
    handle._ctx.refreshBundlePaths?.();
    readonly(versions, "ibex", osInfo.ibexVersion);
    globalThis.__ibex_main_url = handle._ctx.pathToFileURL && proc.argv[1]
      ? handle._ctx.pathToFileURL(proc.argv[1]).href
      : "file://" + (proc.argv[1] || "");
    loadEnv();
    proc.env = environment;
    handle._ctx.resetWarnings?.();
    handle._ctx.configureWarnings?.();
    handle._ctx.restoreIpc?.();
    // Snapshot listeners survive, but the Windows console watches are new.
    if (osInfo.platform === "win32" && !osInfo.restricted) {
      for (const name of ["SIGINT","SIGBREAK"])
        if (proc.listenerCount(name)) host.signalWatch(name,true);
      syncSigwinchWatch();
    }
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
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — changing a Node
  // global leaves the module and the host's own references alone.
  function installGlobal(name, value, enumerable = false) {
    if (!standalone) { globalThis[name] = value; return; }
    Object.defineProperty(globalThis, name, {
      configurable: true, enumerable,
      get() { return value; },
      set(next) { value = next; },
    });
  }
  if (typeof globalThis.Buffer === "undefined") installGlobal("Buffer", Buffer);
  if (typeof globalThis.process === "undefined") installGlobal("process", proc);
  if (standalone) installGlobal("performance", globalThis.performance, true);
  if (typeof globalThis.queueMicrotask === "undefined") globalThis.queueMicrotask = (fn) => Promise.resolve().then(fn);
  globalThis.__ibex_main_url = "file://" + (proc.argv[1] || "");
  globalThis.__ibex_node_modules = modules;

  // @ref LLP 0019.003#3-built-in-identity-and-discovery — each evaluated
  // bridge owns its named bindings. A require alone installs no readers.
  const builtinRefresh = [];
  const hasOwn = Object.hasOwn;
  function bindBuiltin(value, assign) {
    // The standalone process bridge also exposes these two inherited
    // EventEmitter methods. A deleted own export must not read a prototype.
    const read = key => hasOwn(value, key) || (value === proc && (key === "once" || key === "emit"))
      ? value[key] : undefined;
    assign(read);
    builtinRefresh.push(() => assign(read));
  }
  function syncBuiltinESMExports() {
    for (let i = 0; i < builtinRefresh.length; i++) builtinRefresh[i]();
  }

  // @ref LLP 0019.003#4-scheduling — let the next event run after a handled
  // exception. Keep the original throw when no uncaughtException handler exists.
  function reportUncaught(err, origin) {
    // A fatal tick can unwind through the entry checkpoint. Its exit
    // listeners already ran. Do not dispatch or reset the status twice.
    if (!standalone || exiting) return false;
    try {
      proc.emit("uncaughtExceptionMonitor", err, origin);
      if (handle._ctx.captureException?.(err)) return true;
      if (proc.emit("uncaughtException", err, origin)) return true;
    } catch (failure) {
      // A failed fatal exception handler must never re-enter itself.
      try { console.error(failure?.stack || failure); }
      finally { host.exit(7); }
    }
    handle._ctx.reportException?.(err);
    proc.exitCode = 1;
    try { onExit(1); }
    finally {
      // An exit listener can replace status 1, including with zero.
      // Leave the thrown value intact for the host's error report.
      const code = proc.exitCode == null ? 1 : getExitCode();
      handle.failureCode = code;
      handle._ctx.workerFailure?.(err,code);
    }
    return false;
  }
  function uncaught(err, origin = "uncaughtException") {
    if (!reportUncaught(err,origin)) throw err;
  }
  function onEntryException(err,asyncEntry) {
    return reportUncaught(err,asyncEntry || handle._ctx.esmEntry ? "unhandledRejection" : "uncaughtException");
  }
  const then = Promise.prototype.then;
  let waitingForEntry = false;
  function watchEntry(promise) {
    // An entry that fails a later await is a failed module evaluation.
    // Report outside the reaction so a fatal error cannot reject a child.
    waitingForEntry = true;
    Reflect.apply(then,promise,[() => { waitingForEntry = false; },err => {
      waitingForEntry = false;
      ticks.push({fn:uncaught,args:[err,"unhandledRejection"]});
    }]);
  }
  function turn(fn, noArgs = false) {
    if (!standalone) return fn;
    if (noArgs) return () => {
      try { return fn(); }
      catch (err) { uncaught(err); }
    };
    return function (...args) {
      try { return Reflect.apply(fn,this,args); }
      catch (err) { uncaught(err); }
    };
  }
  const handle = {
    onStdinChunk:turn(onStdinChunk), onStdinEof:turn(onStdinEof),
    onChildEvent:turn(onChildEvent), onSignal:turn(onSignal),
    onBeforeExit:turn(onBeforeExit), onExit, failureCode:1,
    refreshRuntime, getExitCode, drainTicks, onEntryException, watchEntry,
    _ctx: {
      Buffer, EventEmitter, iterateEvents, Stream, Readable, Writable, proc, normEnc, turn, uncaught,
      getOsInfo: () => osInfo, activeChildren, modules, closeStream, standalone, envHandler, expandDrivePath, envNamesEqual,
      bindBuiltin, syncBuiltinESMExports, setupReadable, setupWritable, initTransform, encodeString:buffers.encodeString,
      untransferable: buffers.attach(host, proc, modules, () => handle._ctx.pendingDeprecation),
      // @ref LLP 0019.003#32-binary-data — ask the view itself without reading a user tag or constructor.
      viewType: Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype),Symbol.toStringTag).get,
    },
  };
  globalThis.__ibex_cli_handle = handle;
  return handle;
}
