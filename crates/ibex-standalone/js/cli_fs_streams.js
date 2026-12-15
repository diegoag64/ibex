// @ref LLP 0019.003#41-file-io — file streams share the regular stream queues.
export function init(host, handle, files) {
  const {Buffer, Readable, Writable, proc, modules} = handle._ctx;
  const fsMod = modules["node:fs"];
  const {FileHandle, fdValue, fileFlags, fileMode, checkedEncoding, checkSignal, checkFlush, maxTransfer} = files;
  const {fsError, checkInt, toPathStr, abortError} = files.validators;

  function options(opts) {
    if (typeof opts === "string") return {encoding:opts};
    if (opts == null) return {};
    if (typeof opts !== "object") throw handle._ctx.argumentTypeError("options","object",opts);
    checkSignal(opts.signal);
    return opts;
  }

  // Calls through the handle participate in its count of outstanding operations.
  // Deliver stream callbacks outside the promise chain so errors reach the loop.
  function handleOps(file) {
    function operation(name, count) {
      return (fd, ...args) => {
        const cb = args.pop();
        file[name](...args).then(
          result => proc.nextTick(cb, null, result?.[count]),
          err => proc.nextTick(cb, err));
      };
    }
    return {
      read:operation("read","bytesRead"), write:operation("write","bytesWritten"),
      writev:operation("writev","bytesWritten"), fsync:operation("sync"), close:operation("close"),
    };
  }
  function openStream(s, path, opts, writing) {
    const file = opts.fd instanceof FileHandle ? opts.fd : null;
    if (file && opts.fs)
      throw fsError("ERR_METHOD_NOT_IMPLEMENTED", "The FileHandle with fs method is not implemented", Error);
    s._fs = file ? handleOps(file) : opts.fs || fsMod;
    s.fd = opts.fd == null ? null : fdValue(file ? file.fd : opts.fd);
    s.flags = opts.flags ?? (writing ? "w" : "r");
    s.mode = opts.mode ?? 0o666;
    s.start = s.pos = opts.start == null ? undefined : checkInt(opts.start, "start", Number.MAX_SAFE_INTEGER);
    s._emitClose = opts.emitClose !== false;
    s.autoClose = opts.autoClose !== false;
    s._opening = s.fd == null;
    if (opts.fs) {
      const requireFn = name => {
        if (typeof s._fs[name] !== "function")
          throw handle._ctx.argumentTypeError("options.fs." + name, "function", s._fs[name]);
      };
      if (s._opening) requireFn("open");
      if (s.autoClose) requireFn("close");
      if (s._flushFile) requireFn("fsync");
      if (!writing) requireFn("read");
      else {
        if (typeof s._fs.write !== "function") { requireFn("writev"); s._write = null; }
        if (typeof s._fs.writev !== "function") s._writev = null;
      }
    }
    if (s._opening) {
      s.path = toPathStr(path);
      fileFlags(s.flags);
      fileMode(s.mode);
      proc.nextTick(() => {
        if (s.open === (writing ? writeOpen : readOpen)) s.open();
        else customOpen(s, writing);
      });
    }
    if (file) {
      const destroy = () => s.destroy();
      const owner = files.owners.get(file);
      owner.streams++;
      file.once("close", destroy);
      s._detachFile = () => {
        s._detachFile = null;
        owner.streams--;
        file.off("close", destroy);
      };
    }
    if (opts.signal) {
      const abort = () => s.destroy(abortError(opts.signal));
      if (opts.signal.aborted) abort();
      else {
        opts.signal.addEventListener("abort", abort, {once:true});
        s._detachSignal = () => opts.signal.removeEventListener("abort", abort);
      }
    }
  }
  // @ref LLP 0019.003#41-file-io — older subclasses complete open by
  // emitting an event. Intercept only the handoff so a public error still
  // follows EventEmitter's ordinary unhandled-error rules.
  function customOpen(s, writing) {
    const emit = s.emit;
    const own = Object.hasOwn(s,"emit");
    function restore() {
      if (own) s.emit = emit;
      else delete s.emit;
    }
    s.emit = function(name, ...args) {
      if (name !== "open" && name !== "error") return emit.call(this,name,...args);
      restore();
      const pending = s._opening;
      s._opening = false;
      if (pending && s._afterOpen) s._afterOpen();
      const delivered = emit.call(this,name,...args);
      if (pending && name === "open" && !s.destroyed) resumeIO(s,writing);
      return delivered;
    };
    try { s.open(); }
    catch (err) {
      if (!s._opening) throw err;
      restore();
      s._opening = false;
      if (s._afterOpen) s._afterOpen(err);
      else s.destroy(err);
    }
  }
  function resumeIO(s,writing) {
    if (writing) s._pumpWrites();
    else if (s._reading && !s._inFlight) s._read(s.readableHighWaterMark);
  }
  function open(s, writing) {
    s._fs.open(s.path, s.flags, s.mode, (err, fd) => {
      s._opening = false;
      if (!err) s.fd = fd;
      // A stream can expose destroyed before destroy() has run. In that
      // case start the shared teardown instead of dropping the open fd.
      if (s._afterOpen) return s._afterOpen(err);
      if (s.destroyed) return handle._ctx.closeStream(s, err);
      if (err) return s.destroy(err);
      s.emit("open", fd);
      s.emit("ready");
      resumeIO(s,writing);
    });
  }
  function closeStream(s, err, done) {
    s._detachSignal?.();
    s._detachFile?.();
    if (s._opening) {
      s._afterOpen = openErr => {
        s._afterOpen = null;
        closeStream(s, err || openErr, done);
      };
      return;
    }
    if (s.fd == null) return done(err);
    const close = flushErr => {
      s._fs.close(s.fd, closeErr => done(err || flushErr || closeErr));
      s.fd = null;
    };
    if (s._flushFile) s._fs.fsync(s.fd, close);
    else close();
  }
  function onClose(s, cb) {
    if (cb) {
      if (s.closed) proc.nextTick(cb, s.errored);
      else s.once("close", () => cb(s.errored));
    }
  }
  // @ref LLP 0019.003#41-file-io — graceful-fs calls the base constructor
  // with an existing receiver and discards the return value.
  function ReadStream(path, opts) {
    if (!(this instanceof ReadStream)) return new ReadStream(path,opts);
    opts = options(opts);
    Readable.call(this,{highWaterMark:checkInt(opts.highWaterMark ?? 65536,"highWaterMark")});
    this.bytesRead = 0;
    this.end = opts.end == null || opts.end === Infinity ? Infinity : checkInt(opts.end,"end",Number.MAX_SAFE_INTEGER);
    if (opts.start > this.end)
      throw fsError("ERR_OUT_OF_RANGE", 'The value of "start" is out of range. It must be <= "end" (here: ' + this.end + '). Received ' + opts.start, RangeError);
    if (checkedEncoding(opts)) this.setEncoding(opts.encoding);
    openStream(this, path, opts, false);
  }
  class ReadStreamImpl extends Readable {
    open() { open(this, false); }
    get pending() { return this.fd == null; }
    get autoClose() { return this._readAutoDestroy; }
    set autoClose(v) { this._readAutoDestroy = v; }
    _read(size) {
      if (this._opening || this.destroyed) return;
      const n = Math.min(size, maxTransfer, this.end - (this.pos ?? this.bytesRead) + 1);
      if (n <= 0) return this.push(null);
      this._inFlight = true;
      const buf = Buffer.allocUnsafe(n);
      this._fs.read(this.fd, buf, 0, n, this.pos, (err, count) => {
        this._inFlight = false;
        if (this._afterRead) return this._afterRead(err);
        if (this.destroyed) return handle._ctx.closeStream(this, err);
        if (err) {
          if (this.autoClose) return this.destroy(err);
          this.errored = err;
          this._writeErrorEmitted = true;
          return this.emit("error", err);
        }
        if (!count) return this.push(null);
        if (this.pos != null) this.pos += count;
        this.bytesRead += count;
        // A small file should not pin the entire high-water mark in memory.
        if (count === n) this.push(buf);
        else {
          // A short read should retain only the bytes returned by the filesystem.
          const chunk = Buffer.allocUnsafeSlow(count);
          chunk.set(buf.subarray(0, count));
          this.push(chunk);
        }
      });
    }
    close(cb) { onClose(this, cb); this.destroy(); }
    _destroy(err, done) {
      this.readableBuffer.length = this.readableLength = 0;
      if (this._inFlight) this._afterRead = readErr => {
        this._afterRead = null;
        closeStream(this, err || readErr, done);
      };
      else closeStream(this, err, done);
    }
  }

  // Retry the unwritten suffix. A partial write can end inside any entry.
  function writeChunks(s, chunks, vector, done) {
    let index = 0, offset = 0, retries = 0;
    function submit() {
      if (s.destroyed) return done();
      if (vector) {
        const batch = chunks.slice(index);
        if (offset) batch[0] = batch[0].subarray(offset);
        s._fs.writev(s.fd, batch, s.pos, complete);
      } else {
        const chunk = chunks[index];
        s._fs.write(s.fd, chunk, offset, chunk.length - offset, s.pos, complete);
      }
    }
    function complete(err, n) {
      if (err?.code === "EAGAIN") n = 0;
      else if (err) return done(err);
      if (n === 0 && ++retries > 5) return done(fsError("ERR_FS_WRITE_ZERO", "Unable to write file", Error));
      if (n) retries = 0;
      s.bytesWritten += n;
      if (s.pos != null) s.pos += n;
      offset += n;
      while (index < chunks.length && offset >= chunks[index].length) offset -= chunks[index++].length;
      if (index === chunks.length) return done();
      proc.nextTick(submit);
    }
    submit();
  }
  function WriteStream(path, opts) {
    if (!(this instanceof WriteStream)) return new WriteStream(path,opts);
    opts = options(opts);
    Writable.call(this,{highWaterMark:checkInt(opts.highWaterMark ?? 65536,"highWaterMark"),defaultEncoding:checkedEncoding(opts)});
    this.bytesWritten = 0;
    this._waitForWrite = true;
    this._flushFile = checkFlush(opts.flush);
    openStream(this, path, opts, true);
  }
  class WriteStreamImpl extends Writable {
    open() { open(this, true); }
    get autoClose() {
      if (!(this instanceof WriteStream))
        throw fsError("ERR_INVALID_THIS", 'Value of "this" must be of type WriteStream');
      return this._autoDestroy;
    }
    set autoClose(v) { this._autoDestroy = v; }
    get pending() { return this.fd == null; }
    _write(chunk, enc, done) { writeChunks(this, [chunk], false, done); }
    _writev(entries, done) { writeChunks(this, entries.map(entry => entry.chunk), true, done); }
    _destroy(err, done) { closeStream(this, err, done); }
    close(cb) {
      onClose(this, cb);
      if (this.writableFinished) return this.destroy();
      if (!this.autoClose) this.once("finish", () => this.destroy());
      this.end();
    }
  }
  function createReadStream(path, opts) { return new ReadStream(path, opts); }
  function createWriteStream(path, opts) { return new WriteStream(path, opts); }
  for (const [ctor,base,impl] of [[ReadStream,Readable,ReadStreamImpl],[WriteStream,Writable,WriteStreamImpl]]) {
    Object.setPrototypeOf(ctor,base);
    ctor.prototype = impl.prototype;
    Object.defineProperty(ctor.prototype,"constructor",{value:ctor});
  }
  const readOpen = ReadStream.prototype.open, writeOpen = WriteStream.prototype.open;
  fsMod.ReadStream = fsMod.FileReadStream = ReadStream;
  fsMod.WriteStream = fsMod.FileWriteStream = WriteStream;
  fsMod.createReadStream = createReadStream;
  fsMod.createWriteStream = createWriteStream;
  return files.validators;
}
