// @ref LLP 0019.003#52-http-client — single-shot and streaming codecs share the same decoder.
export function init(host, handle) {
  const { Buffer, modules, proc } = handle._ctx;
  const { Transform } = modules["node:stream"];
  const constants = Object.freeze({
    DEFLATE:1, INFLATE:2, GZIP:3, GUNZIP:4, DEFLATERAW:5, INFLATERAW:6, UNZIP:7,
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
  const codes = {};
  for (const key of ["Z_OK","Z_STREAM_END","Z_NEED_DICT","Z_ERRNO","Z_STREAM_ERROR",
                     "Z_DATA_ERROR","Z_MEM_ERROR","Z_BUF_ERROR","Z_VERSION_ERROR"]) {
    codes[key] = constants[key];
    codes[constants[key]] = key;
  }
  function invalid(name,type,value) {
    const kind = name.startsWith("options.") ? "property" : "argument";
    const desc = value == null ? String(value) :
      typeof value === "object" ? "an instance of " + (value.constructor?.name ?? "Object") :
      "type " + typeof value + " (" + modules["node:util"].inspect(value) + ")";
    return Object.assign(new TypeError('The "' + name + '" ' + kind + " must be " + type +
      ". Received " + desc),{code:"ERR_INVALID_ARG_TYPE"});
  }
  function range(name,limit,value) {
    return Object.assign(new RangeError('The value of "' + name + '" is out of range. It must be ' +
      limit + ". Received " + value),{code:"ERR_OUT_OF_RANGE"});
  }
  function number(name,value,min,max,fallback) {
    if ((value === undefined || Number.isNaN(value)) && fallback !== undefined) return fallback;
    if (typeof value !== "number") throw invalid(name,"of type number",value);
    if (!Number.isFinite(value)) throw range(name,"a finite number",value);
    if (value < min || value > max) throw range(name,">= " + min + (max === Infinity ? "" : " and <= " + max),value);
    return Math.trunc(value);
  }
  function binary(value,name) {
    if (name !== "options.dictionary" && typeof value === "string") return Buffer.from(value);
    if (ArrayBuffer.isView(value)) return new Uint8Array(value.buffer,value.byteOffset,value.byteLength);
    if (name !== "data" && value instanceof ArrayBuffer) return new Uint8Array(value);
    const types = name === "data" ? "Buffer, TypedArray, or DataView" : "Buffer, TypedArray, DataView, or ArrayBuffer";
    throw invalid(name,(name === "options.dictionary" ? "" : "of type string or ") + "an instance of " + types,value);
  }
  function crc32(data,value = 0) {
    if (typeof value !== "number") throw invalid("value","of type number",value);
    if (!Number.isInteger(value)) throw range("value","an integer",value);
    if (value < 0 || value > 4294967295) throw range("value",">= 0 && <= 4294967295",value);
    return host.zlibCrc32(value,binary(data,"data"));
  }
  function settings(mode,opts) {
    const size = number("options.chunkSize",opts.chunkSize,64,Infinity,16384);
    const flush = number("options.flush",opts.flush,0,5,0);
    const finish = number("options.finishFlush",opts.finishFlush,0,5,4);
    const max = number("options.maxOutputLength",opts.maxOutputLength,1,Number.MAX_SAFE_INTEGER,Number.MAX_SAFE_INTEGER);
    const window = opts.windowBits === 0 && (mode === 2 || mode === 4 || mode === 7) ? 15 :
      number("options.windowBits",opts.windowBits,mode === 3 ? 9 : 8,15,15);
    const level = number("options.level",opts.level,-1,9,-1);
    const mem = number("options.memLevel",opts.memLevel,1,9,8);
    const strategy = number("options.strategy",opts.strategy,0,4,0);
    const dict = opts.dictionary === undefined ? undefined : binary(opts.dictionary,"options.dictionary");
    const reject = opts.rejectGarbageAfterEnd;
    if (reject !== undefined && typeof reject !== "boolean")
      throw invalid("options.rejectGarbageAfterEnd","of type boolean",reject);
    return {mode,size,flush,finish,max,window,level,mem,strategy,dict,reject,info:!!opts.info};
  }

  const states = new WeakMap();
  const markers = new WeakMap();
  const cleanup = typeof FinalizationRegistry === "function" ?
    new FinalizationRegistry(id => host.zlibClose(id)) : null;

  function release(engine) {
    const state = states.get(engine);
    if (state.id !== undefined) {
      host.zlibClose(state.id);
      cleanup?.unregister(engine);
      state.id = undefined;
    }
  }
  function close(engine) {
    release(engine);
    engine._handle = null;
  }
  function processWindow(engine,input,flush,limit) {
    const state = states.get(engine);
    if (!engine._handle) throw Object.assign(new Error("zlib binding closed"),{code:"ERR_INVALID_STATE"});
    if (state.id === undefined) {
      state.id = host.zlibOpen(state.mode,state.window,state.level,state.mem,state.strategy,
        state.reject ? 1 : 0,state.dict);
      cleanup?.register(engine,state.id,engine);
    }
    let out;
    try { out = host.zlibWrite(state.id,input,flush,state.size,limit); }
    catch (err) {
      if (err.code === "ERR_ZLIB_OUTPUT_LIMIT") throw bufferLimit(state.max);
      if (err.code === "ERR_TRAILING_JUNK_AFTER_STREAM_END")
        throw Object.assign(new TypeError(err.message),{code:err.code});
      if (err.code === "ERR_BUFFER_TOO_LARGE")
        throw Object.assign(new RangeError(err.message),{code:err.code});
      throw Object.assign(new Error(err.message),{code:err.code,errno:err.errno});
    }
    engine.bytesWritten = out.written;
    out.data = new Buffer(out.data.buffer,out.data.byteOffset,out.data.byteLength);
    return out;
  }
  function bufferLimit(max) {
    return Object.assign(new RangeError("Cannot create a Buffer larger than " + max + " bytes"),
      {code:"ERR_BUFFER_TOO_LARGE"});
  }
  function result(engine,chunks,length) {
    const buffer = chunks.length === 1 ? chunks[0] : Buffer.concat(chunks,length);
    return states.get(engine).info ? {buffer,engine} : buffer;
  }
  function processSync(engine,input,flush) {
    const state = states.get(engine);
    try {
      const {data} = processWindow(engine,input,flush,state.max);
      return state.info ? {buffer:data,engine} : data;
    } finally {
      // minizlib intercepts the handle's close method to retain the same
      // dictionary across successive synchronous writes.
      engine._handle?.close();
      engine._handle = null;
    }
  }

  // A flush marker passes through the same writable queue as data. Retain
  // at most the current write on the native side when the reader pauses.
  function processStream(engine,input,flush,done) {
    const state = states.get(engine);
    state.busy = true;
    function finish(error) {
      state.busy = false;
      done(error);
    }
    function next() {
      if (engine.destroyed) return finish();
      let window;
      try {
        window = processWindow(engine,input,flush,state.remaining);
        input = undefined;
      } catch (err) {
        close(engine);
        return finish(err);
      }
      const ready = !window.data.length || engine.push(window.data);
      if (!window.more || engine.destroyed) return finish();
      if (ready) proc.nextTick(next);
      else engine._transformDone = next;
    }
    proc.nextTick(next);
  }

  class Zlib extends Transform {
    get _closed() { return this._handle === null; }
    get bytesRead() { return this.bytesWritten; }
    _transform(chunk,enc,done) {
      const state = states.get(this);
      const marker = markers.get(chunk);
      const flush = marker !== undefined && this.writableEnded && !this._writes.length
        ? state.finish : marker ?? state.flush;
      processStream(this,chunk,flush,done);
    }
    _flush(done) {
      processStream(this,Buffer.alloc(0),states.get(this).finish,err => {
        close(this);
        done(err);
      });
    }
    _destroy(err,done) {
      close(this);
      this._transformDone = null;
      done(err);
    }
    _processChunk(chunk,flush,cb) {
      const input = binary(chunk,"buffer");
      if (typeof cb === "function") return processStream(this,input,flush,cb);
      return processSync(this,input,flush);
    }
    flush(kind,cb) {
      if (typeof kind === "function") { cb = kind; kind = undefined; }
      if (this.writableEnded || this.destroyed) {
        if (cb) proc.nextTick(cb);
        return;
      }
      const marker = Buffer.alloc(0);
      markers.set(marker,number("kind",kind,0,5,3));
      this.write(marker,cb);
    }
    params(level,strategy,cb) {
      level = number("level",level,-1,9);
      strategy = number("strategy",strategy,0,4);
      const state = states.get(this);
      if (state.mode % 2 === 0 || state.mode === 7 || (level === state.level && strategy === state.strategy)) {
        if (cb) proc.nextTick(cb);
        return;
      }
      this.flush(2,err => {
        if (!err && !this._closed) {
          try {
            if (strategy !== 0)
              throw Object.assign(new Error("Changing the compression strategy is unsupported"),{code:"Z_STREAM_ERROR"});
            host.zlibParams(state.id,level);
            this._level = state.level = level;
            this._strategy = state.strategy = strategy;
          } catch (error) { return this.destroy(error); }
        }
        if (cb) cb(err);
      });
    }
    reset() {
      const state = states.get(this);
      if (state.busy) throw new Error("Cannot reset zlib stream while a write is in progress");
      if (this._closed) throw new Error("zlib binding closed");
      release(this);
    }
    close(cb) {
      if (cb) {
        if (this.closed) proc.nextTick(cb);
        else this.once("close",cb);
      }
      this.destroy();
    }
  }

  function create(engine,mode,options) {
    const opts = options ?? {};
    const state = settings(mode,opts);
    Transform.call(engine,{...opts, flush:undefined, transform:undefined, destroy:undefined,
      objectMode:false, readableObjectMode:false, writableObjectMode:false, decodeStrings:true});
    states.set(engine,state);
    engine.bytesWritten = 0;
    engine._level = state.level;
    engine._strategy = state.strategy;
    engine._handle = { reset: () => engine.reset(), close: () => release(engine) };
    return engine;
  }
  function collect(engine,input,cb) {
    const chunks = [], state = states.get(engine);
    state.remaining = state.max;
    engine.on("data",chunk => {
      state.remaining -= chunk.length;
      chunks.push(chunk);
    });
    engine.once("error",cb);
    engine.once("end",() => {
      engine.off("error",cb);
      cb(null,result(engine,chunks,state.max-state.remaining));
    });
    engine.end(input instanceof ArrayBuffer ? new Uint8Array(input) : input);
  }

  const zlib = {crc32};
  Object.defineProperties(zlib,{
    constants:{value:constants,enumerable:true},
    codes:{value:Object.freeze(codes),enumerable:true},
  });
  for (const [name,value] of Object.entries(constants)) {
    if (!name.startsWith("BROTLI_") && !name.startsWith("ZSTD_"))
      Object.defineProperty(zlib,name,{value});
  }
  for (const name of ["Deflate","Inflate","Gzip","Gunzip","DeflateRaw","InflateRaw","Unzip"]) {
    const mode = constants[name.toUpperCase()];
    function Codec(options) {
      if (!new.target && !(this instanceof Codec)) return new Codec(options);
      return create(this,mode,options);
    }
    Object.defineProperty(Codec,"name",{value:name});
    Object.setPrototypeOf(Codec,Zlib);
    Object.setPrototypeOf(Codec.prototype,Zlib.prototype);
    zlib[name] = Codec;
    zlib["create" + name] = options => new Codec(options);
    const method = name[0].toLowerCase() + name.slice(1);
    zlib[method + "Sync"] = (input,options) => {
      const engine = new Codec(options);
      return processSync(engine,binary(input,"buffer"),states.get(engine).finish);
    };
    zlib[method] = (input,options,cb) => {
      if (typeof options === "function") { cb = options; options = undefined; }
      if (typeof cb !== "function") throw invalid("callback","of type function",cb);
      collect(new Codec(options),input,cb);
    };
  }
  modules["node:zlib"] = zlib;
}
