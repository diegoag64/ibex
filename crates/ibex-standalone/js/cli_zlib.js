// @ref LLP 0019.003#52-http-client — single-shot and streaming codecs share the same decoder.
export function init(host, handle) {
  const { modules } = handle._ctx;
  const states = new WeakMap();
  const {setPrototypeOf} = Object;
  const bufferPrototype = handle._ctx.Buffer.prototype;
  let api;
  // Read the buffer limit at first module use. Keep the constants table and
  // constructors out of startup for programs that do not use compression.
  Object.defineProperty(modules,"node:zlib",{enumerable:true,get() {
    return api ??= setup(host,handle,states,raw => setPrototypeOf(raw,bufferPrototype));
  }});
  if (typeof ReadableStream === "function" && !globalThis.CompressionStream)
    webConstructors(modules,states);
}

// @ref LLP 0019.003#47-node-and-web-streams — both sides use the existing
// Web stream adapters, including their flow control and cancellation.
function webConstructors(modules,states) {
  for (const decode of [false,true]) {
    const name = decode ? "DecompressionStream" : "CompressionStream";
    const pairs = new WeakMap();
    class Compression {
      constructor(format) {
        const key = String(format);
        const type = key === "deflate" ? (decode ? "Inflate" : "Deflate")
          : key === "deflate-raw" ? (decode ? "InflateRaw" : "DeflateRaw")
          : key === "gzip" ? (decode ? "Gunzip" : "Gzip")
          : key === "brotli" ? (decode ? "BrotliDecompress" : "BrotliCompress") : undefined;
        if (!type)
          throw Object.assign(new TypeError("Failed to construct '" + name +
            "': 1st argument '" + key + "' is not a valid enum value of type CompressionFormat."),
            {code:"ERR_INVALID_ARG_VALUE"});
        const codec = new modules["node:zlib"][type]({rejectGarbageAfterEnd:decode});
        states.get(codec).web = true;
        pairs.set(this,modules["node:stream"].Duplex.toWeb(codec));
      }
      get readable() { return pairs.get(this).readable; }
      get writable() { return pairs.get(this).writable; }
    }
    Object.defineProperty(Compression,"name",{value:name});
    Object.defineProperties(Compression.prototype,{
      readable:{enumerable:true},writable:{enumerable:true},
      [Symbol.toStringTag]:{value:name,configurable:true},
    });
    Object.defineProperty(globalThis,name,{value:Compression,configurable:true,writable:true});
  }
}

function setup(host,handle,states,asBuffer) {
  const { Buffer, modules, proc } = handle._ctx;
  const maxLength = modules["node:buffer"].kMaxLength;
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
    BROTLI_DECODE:8, BROTLI_ENCODE:9, ZSTD_COMPRESS:10, ZSTD_DECOMPRESS:11,
    BROTLI_OPERATION_PROCESS:0, BROTLI_OPERATION_FLUSH:1, BROTLI_OPERATION_FINISH:2,
    BROTLI_OPERATION_EMIT_METADATA:3, BROTLI_PARAM_MODE:0, BROTLI_MODE_GENERIC:0,
    BROTLI_MODE_TEXT:1, BROTLI_MODE_FONT:2, BROTLI_DEFAULT_MODE:0,
    BROTLI_PARAM_QUALITY:1, BROTLI_MIN_QUALITY:0, BROTLI_MAX_QUALITY:11, BROTLI_DEFAULT_QUALITY:11,
    BROTLI_PARAM_LGWIN:2, BROTLI_MIN_WINDOW_BITS:10, BROTLI_MAX_WINDOW_BITS:24,
    BROTLI_LARGE_MAX_WINDOW_BITS:30, BROTLI_DEFAULT_WINDOW:22, BROTLI_PARAM_LGBLOCK:3,
    BROTLI_MIN_INPUT_BLOCK_BITS:16, BROTLI_MAX_INPUT_BLOCK_BITS:24,
    BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING:4, BROTLI_PARAM_SIZE_HINT:5,
    BROTLI_PARAM_LARGE_WINDOW:6, BROTLI_PARAM_NPOSTFIX:7, BROTLI_PARAM_NDIRECT:8,
    BROTLI_DECODER_RESULT_ERROR:0, BROTLI_DECODER_RESULT_SUCCESS:1,
    BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT:2, BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT:3,
    BROTLI_DECODER_PARAM_DISABLE_RING_BUFFER_REALLOCATION:0, BROTLI_DECODER_PARAM_LARGE_WINDOW:1,
    BROTLI_DECODER_NO_ERROR:0, BROTLI_DECODER_SUCCESS:1,
    BROTLI_DECODER_NEEDS_MORE_INPUT:2, BROTLI_DECODER_NEEDS_MORE_OUTPUT:3,
    BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_NIBBLE:-1, BROTLI_DECODER_ERROR_FORMAT_RESERVED:-2,
    BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_META_NIBBLE:-3, BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_ALPHABET:-4,
    BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_SAME:-5, BROTLI_DECODER_ERROR_FORMAT_CL_SPACE:-6,
    BROTLI_DECODER_ERROR_FORMAT_HUFFMAN_SPACE:-7, BROTLI_DECODER_ERROR_FORMAT_CONTEXT_MAP_REPEAT:-8,
    BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_1:-9, BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_2:-10,
    BROTLI_DECODER_ERROR_FORMAT_TRANSFORM:-11, BROTLI_DECODER_ERROR_FORMAT_DICTIONARY:-12,
    BROTLI_DECODER_ERROR_FORMAT_WINDOW_BITS:-13, BROTLI_DECODER_ERROR_FORMAT_PADDING_1:-14,
    BROTLI_DECODER_ERROR_FORMAT_PADDING_2:-15, BROTLI_DECODER_ERROR_FORMAT_DISTANCE:-16,
    BROTLI_DECODER_ERROR_DICTIONARY_NOT_SET:-19, BROTLI_DECODER_ERROR_INVALID_ARGUMENTS:-20,
    BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MODES:-21, BROTLI_DECODER_ERROR_ALLOC_TREE_GROUPS:-22,
    BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MAP:-25, BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_1:-26,
    BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_2:-27, BROTLI_DECODER_ERROR_ALLOC_BLOCK_TYPE_TREES:-30,
    BROTLI_DECODER_ERROR_UNREACHABLE:-31,
    ZSTD_e_continue:0, ZSTD_e_flush:1, ZSTD_e_end:2, ZSTD_CLEVEL_DEFAULT:3,
    ZSTD_fast:1, ZSTD_dfast:2, ZSTD_greedy:3, ZSTD_lazy:4, ZSTD_lazy2:5,
    ZSTD_btlazy2:6, ZSTD_btopt:7, ZSTD_btultra:8, ZSTD_btultra2:9,
    ZSTD_c_compressionLevel:100, ZSTD_c_windowLog:101, ZSTD_c_hashLog:102, ZSTD_c_chainLog:103,
    ZSTD_c_searchLog:104, ZSTD_c_minMatch:105, ZSTD_c_targetLength:106, ZSTD_c_strategy:107,
    ZSTD_c_enableLongDistanceMatching:160, ZSTD_c_ldmHashLog:161, ZSTD_c_ldmMinMatch:162,
    ZSTD_c_ldmBucketSizeLog:163, ZSTD_c_ldmHashRateLog:164, ZSTD_c_contentSizeFlag:200,
    ZSTD_c_checksumFlag:201, ZSTD_c_dictIDFlag:202, ZSTD_c_nbWorkers:400,
    ZSTD_c_jobSize:401, ZSTD_c_overlapLog:402, ZSTD_d_windowLogMax:100,
    ZSTD_error_no_error:0, ZSTD_error_GENERIC:1, ZSTD_error_prefix_unknown:10,
    ZSTD_error_version_unsupported:12, ZSTD_error_frameParameter_unsupported:14,
    ZSTD_error_frameParameter_windowTooLarge:16, ZSTD_error_corruption_detected:20,
    ZSTD_error_checksum_wrong:22, ZSTD_error_literals_headerWrong:24,
    ZSTD_error_dictionary_corrupted:30, ZSTD_error_dictionary_wrong:32,
    ZSTD_error_dictionaryCreation_failed:34, ZSTD_error_parameter_unsupported:40,
    ZSTD_error_parameter_combination_unsupported:41, ZSTD_error_parameter_outOfBound:42,
    ZSTD_error_tableLog_tooLarge:44, ZSTD_error_maxSymbolValue_tooLarge:46,
    ZSTD_error_maxSymbolValue_tooSmall:48, ZSTD_error_stabilityCondition_notRespected:50,
    ZSTD_error_stage_wrong:60, ZSTD_error_init_missing:62, ZSTD_error_memory_allocation:64,
    ZSTD_error_workSpace_tooSmall:66, ZSTD_error_dstSize_tooSmall:70, ZSTD_error_srcSize_wrong:72,
    ZSTD_error_dstBuffer_null:74, ZSTD_error_noForwardProgress_destFull:80, ZSTD_error_noForwardProgress_inputEmpty:82,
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
    if (value instanceof Uint8Array && name === "data") return value;
    if (ArrayBuffer.isView(value)) {
      const {buffer,byteOffset,byteLength} = value;
      if (byteLength > buffer.byteLength - byteOffset)
        throw range("length","<= " + (buffer.byteLength-byteOffset),byteLength);
      return new Uint8Array(buffer,byteOffset,byteLength);
    }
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
  function frameParams(mode,params) {
    const brotli = mode < 10;
    const limit = brotli ? 8 : mode === 10 ? 402 : 100;
    const pairs = [];
    const seen = new Set();
    for (const name of Object.keys(params ?? {})) {
      const key = Number(name);
      if (!Number.isInteger(key) || key < 0 || key > limit || seen.has(key)) {
        const format = brotli ? "Brotli" : "zstd";
        throw Object.assign(new RangeError(name + " is not a valid " + format + " parameter"),
          {code:"ERR_" + format.toUpperCase() + "_INVALID_PARAM"});
      }
      const value = params[name];
      if (typeof value !== "number" && typeof value !== "boolean")
        throw invalid("options.params[key]","of type number",value);
      pairs.push(key,value | 0);
      seen.add(key);
    }
    return pairs;
  }
  function settings(mode,opts) {
    const size = number("options.chunkSize",opts.chunkSize,64,Infinity,16384);
    const framed = mode >= 8;
    const last = !framed ? 5 : mode < 10 ? 3 : 2;
    const flush = number("options.flush",opts.flush,0,last,0);
    const finish = number("options.finishFlush",opts.finishFlush,0,last,framed ? 2 : 4);
    const max = number("options.maxOutputLength",opts.maxOutputLength,1,Number.MAX_SAFE_INTEGER,maxLength);
    const dict = opts.dictionary === undefined ? undefined : binary(opts.dictionary,"options.dictionary");
    const reject = opts.rejectGarbageAfterEnd;
    if (reject !== undefined && typeof reject !== "boolean")
      throw invalid("options.rejectGarbageAfterEnd","of type boolean",reject);
    const common = {mode,size,flush,finish,last,max,dict,reject,info:!!opts.info};
    if (framed) {
      const params = frameParams(mode,opts.params);
      const pledged = mode === 10 ? opts.pledgedSrcSize : undefined;
      if (pledged !== undefined && typeof pledged !== "number")
        throw Object.assign(new TypeError("pledgedSrcSize must be a number"),{code:"ERR_INVALID_ARG_TYPE"});
      if (pledged !== undefined && (!Number.isSafeInteger(pledged) || pledged < 0))
        throw Object.assign(new RangeError("pledgedSrcSize must be " +
          (pledged < 0 ? "non-negative" : "a safe integer")),{code:"ERR_OUT_OF_RANGE"});
      return {...common,params,pledged,window:15,level:-1,mem:8,strategy:0};
    }
    const window = opts.windowBits === 0 && (mode === 2 || mode === 4 || mode === 7) ? 15 :
      number("options.windowBits",opts.windowBits,mode === 3 ? 9 : 8,15,15);
    const level = number("options.level",opts.level,-1,9,-1);
    const mem = number("options.memLevel",opts.memLevel,1,9,8);
    const strategy = number("options.strategy",opts.strategy,0,4,0);
    return {...common,window,level,mem,strategy};
  }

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
  function open(engine,state) {
    try {
      state.id = host.zlibOpen(state.mode,state.window,state.level,state.mem,state.strategy,
        state.reject ? 1 : 0,state.dict,state.pledged,...(state.params ?? []));
    } catch (err) {
      throw Object.assign(new Error(err.message),{code:err.code});
    }
    cleanup?.register(engine,state.id,engine);
  }
  function errorCode(err) {
    if (err.code !== "ERR_ZSTD" && err.code !== "ERR_BROTLI_DECODER") return err.code;
    const prefix = err.code === "ERR_ZSTD" ? "ZSTD_error_" : "BROTLI_DECODER_ERROR_";
    for (const name of Object.keys(constants)) {
      if (name.startsWith(prefix) && constants[name] === err.errno)
        return err.code === "ERR_ZSTD" ? name : "ERR_" + name.slice("BROTLI_DECODER".length);
    }
    return err.code;
  }
  function processWindow(engine,input,flush,limit) {
    const state = states.get(engine);
    if (!engine._handle) throw Object.assign(new Error("zlib binding closed"),{code:"ERR_INVALID_STATE"});
    if (state.id === undefined) open(engine,state);
    let out;
    try { out = host.zlibWrite(state.id,input,flush,state.size,limit); }
    catch (err) { throw codecError(err,state.max); }
    engine.bytesWritten = out.written;
    out.data = asBuffer(out.data);
    return out;
  }
  function codecError(err,max) {
    if (err.code === "ERR_ZLIB_OUTPUT_LIMIT") return bufferLimit(max);
    if (err.code === "ERR_TRAILING_JUNK_AFTER_STREAM_END")
      return Object.assign(new TypeError(err.message),{code:err.code});
    if (err.code === "ERR_BUFFER_TOO_LARGE")
      return Object.assign(new RangeError(err.message),{code:err.code});
    return Object.assign(new Error(err.message),{code:errorCode(err),errno:err.errno});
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
        if (state.web && !(err instanceof TypeError)) err = new TypeError(err.message,{cause:err});
        return finish(err);
      }
      const ready = !window.data.length || engine.push(window.data);
      if (window.trailing && !engine.readableEnded) engine.push(null);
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
      if (this._outOffset < 0 || this._outOffset > this._chunkSize)
        throw range("offset",">= 0 and <= " + this._chunkSize,this._outOffset);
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
      const state = states.get(this);
      markers.set(marker,number("kind",kind,0,state.last,state.mode >= 8 ? 1 : 3));
      this.write(marker,cb);
    }
    params(level,strategy,cb) {
      level = number("level",level,-1,9);
      strategy = number("strategy",strategy,0,4);
      const state = states.get(this);
      if (state.mode % 2 === 0 || state.mode >= 7 || (level === state.level && strategy === state.strategy)) {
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
    engine._chunkSize = state.size;
    engine._outOffset = 0;
    engine._level = state.level;
    engine._strategy = state.strategy;
    engine._handle = { reset: () => engine.reset(), close: () => release(engine) };
    // Parameter errors are observable at construction, before the first write.
    if (state.params?.length) open(engine,state);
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
  const frames = {BrotliCompress:9,BrotliDecompress:8,ZstdCompress:10,ZstdDecompress:11};
  let warned = false;
  for (const name of ["Deflate","Inflate","Gzip","Gunzip","DeflateRaw","InflateRaw","Unzip",...Object.keys(frames)]) {
    const mode = frames[name] ?? constants[name.toUpperCase()];
    function Codec(options) {
      if (!new.target && !(this instanceof Codec)) {
        if (!warned && mode < 8 && !proc.noDeprecation) {
          warned = true;
          proc.emitWarning("Instantiating " + name + " without the 'new' keyword has been deprecated.",
            "DeprecationWarning","DEP0184");
        }
        return new Codec(options);
      }
      return create(this,mode,options);
    }
    Object.defineProperty(Codec,"name",{value:name});
    Object.setPrototypeOf(Codec,Zlib);
    Object.setPrototypeOf(Codec.prototype,Zlib.prototype);
    if (mode >= 10) Object.defineProperty(Codec.prototype,"params",{value:undefined});
    zlib[name] = Codec;
    zlib["create" + name] = options => new Codec(options);
    const method = name[0].toLowerCase() + name.slice(1);
    let defaults;
    zlib[method + "Sync"] = (input,options) => {
      // @ref LLP 0019.003#52-http-client — an optionless sync call exposes
      // neither an engine nor stream hooks. Keep explicit options observable.
      if (options === undefined && host.zlibSync) {
        const s = defaults ??= settings(mode,Object.create(null));
        const data = binary(input,"buffer");
        try {
          return asBuffer(host.zlibSync(mode,s.window,s.level,s.mem,s.strategy,0,data,s.finish,s.size,s.max));
        } catch (err) { throw codecError(err,s.max); }
      }
      const engine = new Codec(options);
      return processSync(engine,binary(input,"buffer"),states.get(engine).finish);
    };
    zlib[method] = (input,options,cb) => {
      if (typeof options === "function") { cb = options; options = undefined; }
      if (typeof cb !== "function") throw invalid("callback","of type function",cb);
      collect(new Codec(options),input,cb);
    };
  }
  return zlib;
}
