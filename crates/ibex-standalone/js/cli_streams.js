// @ref LLP 0019.003#47-node-and-web-streams — share WebCore's branded
// streams and the ordinary Node queues. Only explicit consumers collect a body.
export function init(host, handle, web) {
  const ctx = handle._ctx;
  const {Buffer, proc, modules} = ctx;
  ctx.readableStreamTee = web?.ReadableStreamTee;
  const {Blob} = modules["node:buffer"];
  if (web?.resolveObjectURL) modules["node:buffer"].resolveObjectURL = web.resolveObjectURL;
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — let adapters
  // wrap Headers methods without changing the originals used by Fetch.
  const CoreHeaders = globalThis.Headers;
  if (web && CoreHeaders && Object.isFrozen(CoreHeaders)) {
    class Headers extends CoreHeaders {
      static [Symbol.hasInstance](value) {
        // Include headers returned by Request and Response, even through
        // a constructor proxy. Derived classes retain normal instanceof.
        if (this.prototype === Headers.prototype) return value instanceof CoreHeaders;
        return Function.prototype[Symbol.hasInstance].call(this,value);
      }
    }
    for (const key of Reflect.ownKeys(CoreHeaders.prototype)) {
      if (key === "constructor") continue;
      const desc = Object.getOwnPropertyDescriptor(CoreHeaders.prototype,key);
      desc.configurable = true;
      if ("value" in desc) desc.writable = true;
      Object.defineProperty(Headers.prototype,key,desc);
    }
    globalThis.Headers = Headers;
  }
  // @ref LLP 0019.003#47-node-and-web-streams — frameworks pass an
  // IncomingMessage directly to Request. Pull one chunk per Web read.
  if (web) {
    const {ReadableStream} = globalThis;
    // @ref LLP 0019.003#47-node-and-web-streams — one network pull
    // permits one frame. The reader and any unconsumed tail stay here.
    function uploadReader(body,length,signal) {
      let remaining = length === null ? Infinity : Number(length);
      const reader = body.getReader();
      let tail, closed = false;
      function finish(cancel) {
        if (closed) return;
        closed = true;
        tail = undefined;
        if (cancel) reader.cancel(signal.reason).catch(() => {});
        reader.releaseLock();
      }
      return async function pull(id) {
        if (id === undefined) return finish(true);
        try {
          while (!tail?.length) {
            const item = await reader.read();
            if (closed) return;
            if (item.done) {
              if (remaining && length !== null) throw new TypeError("Request body length mismatch");
              finish(false);
              return host.fetchUpload(id,null);
            }
            const chunk = item.value;
            if (typeof chunk === "string") tail = Buffer.from(chunk);
            else if (ArrayBuffer.isView(chunk)) tail = new Uint8Array(chunk.buffer,chunk.byteOffset,chunk.byteLength);
            else if (chunk instanceof ArrayBuffer) tail = new Uint8Array(chunk);
            else throw new TypeError("Invalid upload chunk");
            remaining -= tail.length;
            if (remaining < 0) throw new TypeError("Request body length mismatch");
          }
          const frame = tail.subarray(0,65536);
          tail = tail.subarray(frame.length);
          host.fetchUpload(id,frame);
        } catch (cause) {
          if (closed) return;
          finish(true);
          host.fetchUpload(id,undefined,new TypeError("fetch failed",{cause}));
        }
      };
    }
    if (host.fetchUpload) web.installFetchUpload((body,headers,signal,source) => {
      if (headers.has("transfer-encoding")) throw new TypeError("Invalid transfer-encoding header");
      const length = headers.get("content-length");
      if (length !== null && !/^\d+$/.test(length)) throw new TypeError("Invalid content-length");
      let read = uploadReader(body,length,signal);
      let current = 0;
      function pull(id,hop) {
        if (id !== undefined && hop !== current) {
          // An early redirect can arrive before the previous read finishes.
          read();
          read = uploadReader(source.stream(),length,signal);
          current = hop;
        }
        return read(id);
      }
      return Object.defineProperty(pull,"replayable",{value:source !== null});
    });
    web.installIterableBody((source,method) => {
      const iterator = method.call(source);
      const next = iterator.next;
      if (typeof next !== "function") throw new TypeError("Invalid async iterator");
      return new ReadableStream({
        async pull(controller) {
          const item = await next.call(iterator);
          if (!item || typeof item !== "object") throw new TypeError("Invalid iterator result");
          if (item.done) return controller.close();
          const chunk = item.value;
          controller.enqueue(new Uint8Array(chunk instanceof Uint8Array ? chunk : Buffer.from(chunk)));
        },
        async cancel() { await iterator.return?.(); },
      },{highWaterMark:0});
    });
  }
  const stream = modules["node:stream"];
  const {Readable, Writable, Duplex} = stream;
  const invalid = name => Object.assign(new TypeError("Invalid " + name),{code:"ERR_INVALID_ARG_TYPE"});
  const locked = () => Object.assign(new TypeError("Invalid state: stream is locked"),{code:"ERR_INVALID_STATE"});
  const premature = () => Object.assign(new Error("Premature close"),{code:"ERR_STREAM_PREMATURE_CLOSE"});
  const aborted = signal => Object.assign(
    new Error("The operation was aborted", signal ? {cause:signal.reason} : undefined),
    {code:"ABORT_ERR",name:"AbortError"});
  const isBufferSource = value => value instanceof ArrayBuffer ||
    (typeof SharedArrayBuffer !== "undefined" && value instanceof SharedArrayBuffer);
  const isNode = s => s instanceof Readable || s instanceof Writable;
  const check = (s, cls, name) => { if (!(s instanceof cls)) throw invalid(name); };
  function options(opts) {
    if (!opts || typeof opts !== "object") throw invalid("options");
    if (opts.signal !== undefined && !(opts.signal instanceof AbortSignal)) throw invalid("options.signal");
    if (opts.objectMode !== undefined && typeof opts.objectMode !== "boolean") throw invalid("options.objectMode");
  }

  // The Web lock must be acquired synchronously, even for the promise APIs.
  function iterable(input) {
    if (web?.isReadableStream(input) && input.locked) throw locked();
    if (!input || !(input[Symbol.asyncIterator] || input[Symbol.iterator])) throw invalid("stream");
    return input;
  }
  async function collect(input,signal) {
    const parts = [];
    for await (const chunk of iterable(input)) {
      if (signal?.aborted) throw aborted(signal);
      parts.push(chunk);
    }
    return parts;
  }
  async function blob(input) {
    if (!Blob) throw Object.assign(new Error("Blob requires Web support"),{code:"ERR_METHOD_NOT_IMPLEMENTED"});
    return new Blob(await collect(input));
  }
  async function arrayBuffer(input) {
    if (Blob) return (await blob(input)).arrayBuffer();
    const parts = await collect(input);
    const data = Buffer.concat(parts.map(v => ArrayBuffer.isView(v) ?
      Buffer.from(v.buffer,v.byteOffset,v.byteLength) : Buffer.from(isBufferSource(v) ? v : String(v))));
    return data.buffer.slice(data.byteOffset,data.byteOffset + data.byteLength);
  }
  async function bytes(input) { return new Uint8Array(await arrayBuffer(input)); }
  async function buffer(input) { return Buffer.from(await arrayBuffer(input)); }
  async function text(input) {
    const decoder = new TextDecoder();
    let result = "";
    for await (const chunk of iterable(input)) {
      if (typeof chunk === "string") result += chunk;
      else {
        if (!ArrayBuffer.isView(chunk) && !isBufferSource(chunk)) throw invalid("input");
        result += decoder.decode(chunk,{stream:true});
      }
    }
    return result + decoder.decode();
  }
  async function json(input) { return JSON.parse(await text(input)); }
  modules["node:stream/consumers"] = {arrayBuffer,blob,buffer,bytes,json,text};

  stream.isDisturbed = s => !!(web?.isDisturbed(s) || s?.readableDidRead || s?.readableAborted);
  stream.isDestroyed = s => isNode(s) ? s.destroyed : null;
  stream.isErrored = s => !!s?.errored || web?.state(s) === "errored";
  stream.isReadable = s => web?.isReadableStream(s) ? web.state(s) === "readable" :
    s instanceof Readable ? !!(s.readable && !s.destroyed && !s.errored) : null;
  stream.isWritable = s => web?.isWritableStream(s) ? web.state(s) === "writable" :
    s instanceof Writable ? !!s.writable : null;
  // @ref LLP 0019.003#47-node-and-web-streams — emitClose:false hides
  // the event, not the completion of an asynchronous destroy hook.
  const silent = new WeakMap();
  ctx.observeSilentClose = (s,fn) => {
    if (s._emitClose !== false || s.closed) return;
    let observers = silent.get(s);
    if (!observers) silent.set(s,observers = new Set());
    observers.add(fn);
    return () => observers.delete(fn);
  };
  ctx.silentClose = s => {
    const observers = silent.get(s);
    if (!observers) return;
    silent.delete(s);
    for (const notify of observers) notify();
  };
  stream.addAbortSignal = (signal,s) => {
    if (!signal || typeof signal.aborted !== "boolean") throw invalid("signal");
    if (!isNode(s) && !web?.state(s)) throw invalid("stream");
    const cancel = () => isNode(s) ? s.destroy(aborted(signal)) : web.error(s,aborted(signal));
    if (signal.aborted) cancel();
    else {
      signal.addEventListener("abort",cancel,{once:true});
      stream.finished(s,{cleanup:true},() => signal.removeEventListener("abort",cancel));
    }
    return s;
  };
  // @ref LLP 0019.003#47-node-and-web-streams — preserve each half's
  // queue and propagate a failure across both halves of a joined stream.
  function joinStreams(input, output, job, onDestroy) {
    const target = new Duplex({
      readable:!!input, writable:!!output,
      readableObjectMode:!!input?.readableObjectMode,
      writableObjectMode:!!output?.writableObjectMode,
      read:pull,
      write(chunk,enc,done) { output.write(chunk,enc,done); },
      final(done) {
        output.end(err => {
          if (err || !job) return done(err);
          job.then(() => done(),done);
        });
      },
      destroy(err,done) {
        if (input) input.removeListener("readable",pull).removeListener("end",end);
        function close(error) {
          if (input && !input.destroyed && !input.readableEnded) input.destroy(error);
          if (output && !output.destroyed && !output.writableFinished) output.destroy(error);
          done(error);
        }
        if (onDestroy) onDestroy(err,close);
        else close(err);
      },
    });
    function pull() {
      if (!target._reading || target.destroyed) return;
      const chunk = input.read();
      if (chunk !== null) target.push(chunk);
    }
    const fail = err => target.destroy(err);
    const end = () => target.push(null);
    if (input) {
      input.on("readable",pull).once("end",end);
      stream.finished(input,{writable:false,cleanup:true},err => {
        if (err) fail(err);
        else if (!target._eof) end();
      });
    }
    if (output) stream.finished(output,{readable:false,cleanup:true},err => {
      if (err) fail(err);
      else if (!target.writableEnded) target.end();
    });
    job?.catch(fail);
    return target;
  }
  Duplex.from = body => {
    if (body instanceof Duplex) return body;
    if (typeof body === "function") {
      const controller = new AbortController();
      const input = new stream.PassThrough({objectMode:true,highWaterMark:1});
      // The function has to consume EOF before the writer can finish.
      // If it throws, let its own error win over iterator cancellation.
      const drained = Promise.withResolvers();
      async function* source() {
        for await (const chunk of input.iterator({destroyOnReturn:false})) yield chunk;
        drained.resolve();
      }
      const cancel = (err,close) => {
        controller.abort(err);
        drained.resolve();
        close(err);
      };
      const result = body(source(),{signal:controller.signal});
      // @ref LLP 0019.003#47-node-and-web-streams — a factory may
      // return its own writable end. Pipe into it, never the unused iterator.
      if (result instanceof Duplex) return result;
      if (result?.[Symbol.asyncIterator] || result?.[Symbol.iterator])
        return joinStreams(Readable.from(result),input,drained.promise,cancel);
      if (typeof result?.then !== "function")
        throw Object.assign(new TypeError("Expected an iterable or promise"),{code:"ERR_INVALID_RETURN_VALUE"});
      const job = Promise.resolve(result).then(value => {
        if (value != null)
          throw Object.assign(new TypeError("Expected a void result"),{code:"ERR_INVALID_RETURN_VALUE"});
      });
      return joinStreams(null,input,Promise.all([job,drained.promise]),cancel);
    }
    if (body instanceof Readable) return joinStreams(body,null);
    if (body instanceof Writable) return joinStreams(null,body);
    if (web?.isReadableStream(body)) return joinStreams(Readable.fromWeb(body),null);
    if (web?.isWritableStream(body)) return joinStreams(null,Writable.fromWeb(body));
    if (Blob && body instanceof Blob) body = body.arrayBuffer();
    if (typeof body?.then === "function") {
      const input = new Duplex({objectMode:true,writable:false,read(){}});
      Promise.resolve(body).then(value => {
        if (value != null) input.push(value);
        input.push(null);
      },err => input.destroy(err));
      return input;
    }
    if (body?.[Symbol.iterator] || body?.[Symbol.asyncIterator])
      return joinStreams(Readable.from(body),null);
    if (body?.readable || body?.writable) {
      let {readable,writable} = body;
      if (readable && !(readable instanceof Readable)) readable = Duplex.from(readable);
      if (writable && !(writable instanceof Writable)) writable = Duplex.from(writable);
      return joinStreams(readable,writable);
    }
    throw invalid("body");
  };

  // @ref LLP 0019.003#47-node-and-web-streams — a write occupies its
  // slot until the other side requests more. EOF waits for consumption.
  stream.duplexPair = function duplexPair(opts) {
    function side(peer) {
      let ready;
      const socket = new Duplex({
        ...opts,
        read() {
          const done = ready;
          ready = undefined;
          if (done) done();
        },
        write(chunk, enc, done) {
          if (chunk.length === 0) return proc.nextTick(done);
          peer().send(chunk,done);
        },
        final(done) {
          const other = peer().socket;
          other.once("end",done);
          other.push(null);
        },
        destroy(err,done) {
          proc.nextTick(() => {
            const other = peer().socket;
            if (other.destroyed) return;
            if (err) other.destroy();
            else other.push(null);
          });
          done(err);
        },
      });
      return {socket,send(chunk,done) {
        ready = done;
        socket.push(chunk);
      }};
    }
    const left = side(() => right);
    const right = side(() => left);
    return [left.socket,right.socket];
  };

  // @ref LLP 0019.003#47-node-and-web-streams — expose only the ends
  // left open by the pipeline. A closed pair of ends still has a job.
  stream.compose = function compose(...stages) {
    if (!stages.length)
      throw Object.assign(new TypeError('The "streams" argument must be specified'),{code:"ERR_MISSING_ARGS"});
    if (stages.length === 1) return Duplex.from(stages[0]);
    const last = stages.length - 1;
    for (let i = 0; i <= last; i++) {
      let s = stages[i];
      if (web?.isReadableStream(s?.readable) && web.isWritableStream(s.writable))
        s = Duplex.fromWeb(s,{objectMode:true});
      else if (web?.isReadableStream(s)) s = Readable.fromWeb(s,{objectMode:true});
      else if (web?.isWritableStream(s)) s = Writable.fromWeb(s,{objectMode:true});
      else if (!isNode(s)) s = Duplex.from(s);
      if ((i && !s.writable) || (i < last && !s.readable))
        throw Object.assign(new TypeError("Invalid stream at index " + i),{code:"ERR_INVALID_ARG_VALUE"});
      stages[i] = s;
    }
    const head = stages[0], tail = stages[last];
    const input = tail.readable ? tail : null;
    const output = head.writable ? head : null;
    const job = Promise.withResolvers();
    let settled = false;
    const result = joinStreams(input,output,job.promise,(err,close) => {
      if (settled) return close(err);
      if (!err && (!head.readableEnded || !tail.writableFinished)) err = aborted();
      for (const stage of stages) stage.destroy(err);
      // The source can have asynchronous cleanup. Report its failure
      // before notifying the caller waiting on the outer stream.
      job.promise.then(() => close(err),cause => close(err || cause));
    });
    if (!input && !output) result._waitForClose = true;
    stream.pipeline(...stages,err => {
      settled = true;
      if (err) job.reject(err);
      else {
        job.resolve();
        if (!input && !output) result.destroy();
      }
    });
    return result;
  };

  // @ref LLP 0019.003#47-node-and-web-streams — limit work in flight
  // independently of completed values waiting behind an earlier item.
  function operationOptions(opts) {
    if (opts == null) return;
    if (typeof opts !== "object" || Array.isArray(opts)) throw ctx.argumentTypeError("options","object",opts);
    if (opts.signal != null && typeof opts.signal.aborted !== "boolean")
      throw ctx.argumentTypeError("options.signal","AbortSignal",opts.signal);
  }
  function checkCallback(fn) {
    if (typeof fn !== "function") throw ctx.argumentTypeError("fn","function",fn);
  }
  function range(name) {
    const e = Object.assign(new RangeError("Invalid " + name),{code:"ERR_OUT_OF_RANGE"});
    Object.defineProperty(e,"toString",{value() { return "RangeError [ERR_OUT_OF_RANGE]: " + this.message; }});
    return e;
  }
  function ordered(source,fn,opts) {
    checkCallback(fn);
    operationOptions(opts);
    const concurrency = Math.floor(opts?.concurrency ?? 1);
    const buffer = Math.floor(opts?.highWaterMark ?? concurrency - 1);
    if (!Number.isSafeInteger(concurrency) || concurrency < 1) throw range("options.concurrency");
    if (!Number.isSafeInteger(buffer) || buffer < 0) throw range("options.highWaterMark");
    return run();
    async function* run() {
      const signal = AbortSignal.any(opts?.signal ? [opts.signal] : []);
      const context = {signal};
      const iter = source[Symbol.asyncIterator]();
      const queue = [];
      let active = 0, pulling = false, ended = false, stopped = false;
      let waiting;
      function wake() {
        const resolve = waiting;
        waiting = null;
        resolve?.();
      }
      // @ref LLP 0019.003#47-node-and-web-streams — a rejection stops
      // new work but belongs to its position in the input. An earlier
      // predicate may still decide the result before that position.
      function rejectInput(err) {
        if (stopped) return;
        stopped = true;
        queue.push({ready:true,failed:true,result:err});
        wake();
      }
      function settle(slot,failed,result) {
        active--;
        slot.failed = failed;
        slot.result = result;
        slot.ready = true;
        if (failed) stopped = true;
        wake();
        pump();
      }
      function pump() {
        if (pulling || ended || stopped || active >= concurrency ||
            queue.length >= concurrency + buffer) return;
        pulling = true;
        iter.next().then(({value,done}) => {
          pulling = false;
          if (stopped) return;
          if (done) { ended = true; wake(); return; }
          if (signal.aborted) { rejectInput(aborted()); return; }
          const slot = {value,ready:false};
          queue.push(slot);
          active++;
          let result;
          try { result = fn(value,context); }
          catch (err) { settle(slot,true,err); return; }
          Promise.resolve(result).then(
            mapped => settle(slot,false,mapped),
            err => settle(slot,true,err));
          pump();
        },rejectInput);
      }
      try {
        while (true) {
          pump();
          const slot = queue[0];
          if (slot?.ready) {
            if (slot.failed) throw slot.result;
            if (signal.aborted) throw aborted();
            yield slot;
            queue.shift();
          }
          else if (ended && !queue.length) return;
          else await new Promise(resolve => { waiting = resolve; });
        }
      } finally {
        stopped = true;
        if (!ended) await iter.return?.();
      }
    }
  }
  async function* results(items,mode) {
    for await (const item of items) {
      if (mode === "filter") {
        if (item.result) yield item.value;
      } else if (mode === "flatMap") {
        for await (const value of item.result) yield value;
      } else yield item.result;
    }
  }
  function operator(name,fn,length = fn.length) {
    function method(...args) {
      if (new.target)
        throw Object.assign(new TypeError("Illegal constructor"),{code:"ERR_ILLEGAL_CONSTRUCTOR"});
      return Reflect.apply(fn,this,args);
    }
    Object.defineProperties(method,{
      name:{value:name,configurable:true}, length:{value:length,configurable:true},
    });
    Object.defineProperty(Readable.prototype,name,{value:method,writable:true,configurable:true});
  }
  operator("compose",function compose(stage,opts) {
    if (opts != null) options(opts);
    const result = stream.compose(this,stage);
    return opts?.signal ? stream.addAbortSignal(opts.signal,result) : result;
  });
  for (const mode of ["map","filter","flatMap"]) operator(mode,function(fn,opts) {
    return Readable.from(results(ordered(this,fn,opts),mode));
  });
  for (const mode of ["forEach","some","every","find"]) operator(mode,async function(fn,opts) {
    for await (const item of ordered(this,fn,opts)) {
      if (mode === "some" && item.result) return true;
      if (mode === "every" && !item.result) return false;
      if (mode === "find" && item.result) return item.value;
    }
    if (mode === "some" || mode === "every") return mode === "every";
  }, mode === "some" || mode === "every" ? 1 : 2);
  async function* slice(source,count,take,signal) {
    if (signal?.aborted) throw aborted();
    for await (const value of source) {
      if (signal?.aborted) throw aborted();
      if (take && !count) return;
      if (!take && count > 0) { count--; continue; }
      yield value;
      if (take && !--count) return;
    }
  }
  for (const mode of ["take","drop"]) operator(mode,function(n,opts) {
    operationOptions(opts);
    const count = Number(n) || 0;
    if (count < 0) throw range("number");
    return Readable.from(slice(this,Math.ceil(count),mode === "take",opts?.signal));
  }, 1);
  operator("toArray",async function(opts) {
    operationOptions(opts);
    return collect(this,opts?.signal);
  });
  operator("reduce",async function(fn,initial,opts) {
    checkCallback(fn);
    operationOptions(opts);
    const controller = new AbortController();
    const context = {signal:controller.signal};
    const signal = opts?.signal;
    const abort = () => controller.abort();
    let seen = arguments.length > 1;
    let result = initial;
    if (signal?.aborted) {
      // @ref LLP 0019.003#47-node-and-web-streams — even a pre-aborted
      // reduction must deliver its error to the stream's destroy hook.
      const err = aborted(signal);
      const closed = stream.promises.finished(this,{cleanup:true});
      this.destroy(err);
      await closed;
      throw err;
    }
    signal?.addEventListener("abort",abort,{once:true});
    try {
      for await (const value of this) {
        if (signal?.aborted) throw aborted();
        result = seen ? await fn(result,value,context) : value;
        seen = true;
      }
      if (!seen) throw Object.assign(new TypeError("Reduce of an empty stream requires an initial value"),
        {code:"ERR_MISSING_ARGS"});
      return result;
    } finally {
      signal?.removeEventListener("abort",abort);
      controller.abort();
    }
  });

  // Web stages use object mode internally. A pair of strings must remain
  // two strings when both the source and destination are Web streams.
  ctx.preparePipeline = stages => {
    const last = stages.length-1;
    if (!stages.some(s => typeof s === "function" || web?.state(s) || web?.isWritableStream(s?.writable))) return;
    const controller = new AbortController();
    const options = {signal:controller.signal};
    const bridge = {objectMode:true,highWaterMark:1};
    const graph = {consumes:new Set(),abort:err => controller.abort(err)};
    for (let i = 0; i <= last; i++) {
      const stage = stages[i];
      if (typeof stage === "function") {
        const input = stages[i-1];
        const result = i ? stage(input[Symbol.asyncIterator] ? input :
          Readable.prototype[Symbol.asyncIterator].call(input),options) : stage(options);
        if (i) graph.consumes.add(i);
        if (i === last) graph.ownsOutput = true;
        if (i === last && typeof result?.then === "function") {
          const sink = stages[i] = new stream.PassThrough({objectMode:true});
          Promise.resolve(result).then(value => {
            if (!sink.destroyed) { graph.value = value; sink.end(value); }
          },err => sink.destroy(err));
        } else {
          if (!result?.[Symbol.asyncIterator] && (i || !result?.[Symbol.iterator]))
            throw Object.assign(new TypeError("Invalid pipeline function result"),{code:"ERR_INVALID_RETURN_VALUE"});
          stages[i] = result instanceof Readable ? result : Readable.from(result);
          // A generator at the end still needs a consumer. Expose its
          // output through a duplex so pipeline can track the write side.
          if (i === last) stages.push(new stream.PassThrough({objectMode:true}));
        }
      } else if (web?.isReadableStream(stage)) {
        stages[i] = Readable.fromWeb(stage,bridge);
      } else if (web?.isWritableStream(stage)) {
        stages[i] = Writable.fromWeb(stage,bridge);
        if (i === last) graph.destination = stage;
      } else if (web?.isWritableStream(stage?.writable) && web.isReadableStream(stage.readable)) {
        stages[i] = Duplex.fromWeb(stage,bridge);
        if (i === last) graph.destination = stage;
      } else if (!i && !stage?.pipe) stages[i] = Readable.from(Buffer.isBuffer(stage) ? stage.values() : stage);
    }
    return graph;
  };
  if (!web) return;
  ctx.webStreams = web;

  // A push can synchronously run user listeners. Stop the producer at the
  // Web queue limit and resume only when a pull requests additional data.
  Readable.toWeb = (source, opts = {}) => {
    check(source,Readable,"streamReadable");
    options(opts);
    const {type} = opts;
    if (type !== undefined && type !== "bytes")
      throw Object.assign(new TypeError("Invalid options.type"),{code:"ERR_INVALID_ARG_VALUE"});
    const raw = type === "bytes";
    const highWaterMark = source.readableHighWaterMark;
    const strategy = opts.strategy ?? (raw || source.readableObjectMode ? {highWaterMark} :
      {highWaterMark,size:part => part.byteLength ?? part.length ?? 1});
    let controller, ended = false, unwatch;
    function detach() {
      unwatch?.();
      source.off("data",data).off("error",stop).off("end",end).off("close",close);
    }
    function stop(err) {
      if (ended) return;
      ended = true;
      detach();
      if (err) controller.error(err);
      else controller.close();
    }
    const end = () => stop();
    const close = () => ended ? detach() : stop(source.errored || (!source.readableEnded && premature()));
    function data(chunk) {
      if (ended) return;
      // Byte controllers transfer storage. Never detach a Node Buffer or a
      // view that the producer can use again after emitting the chunk.
      try {
        if (ArrayBuffer.isView(chunk) && (raw || !source.readableObjectMode))
          chunk = new Uint8Array(new Uint8Array(chunk.buffer,chunk.byteOffset,chunk.byteLength));
        controller.enqueue(chunk);
        if (controller.desiredSize <= 0) source.pause();
      } catch (e) { source.destroy(e); }
    }
    return new ReadableStream({
      type,
      start(c) {
        controller = c;
        if (source.readableEnded || source.closed) return stop(source.errored);
        source.pause();
        unwatch = ctx.observeSilentClose(source,close);
        source.on("error",stop).on("end",end).on("close",close).on("data",data);
      },
      pull() { if (!ended) source.resume(); },
      cancel(reason) {
        if (ended) return;
        ended = true;
        source.off("data",data).off("end",end);
        // Keep the error listener through _destroy, even without a public close.
        source.destroy(reason);
      }
    },strategy);
  };

  Writable.toWeb = sink => {
    check(sink,Writable,"streamWritable");
    let controller, ended = false, closing = false, pending, unwatch;
    const stop = err => {
      if (ended) return;
      ended = true;
      unwatch?.();
      sink.off("finish",finish).off("error",stop).off("close",close);
      if (err) {
        pending?.reject(err);
        controller.error(err);
      } else pending?.resolve();
    };
    const finish = () => stop(closing ? undefined : premature());
    const close = () => stop(sink.errored || (!sink.writableFinished && premature()));
    return new WritableStream({
      start(c) {
        controller = c;
        if (sink.closed || sink.writableFinished) return stop(sink.errored || premature());
        unwatch = ctx.observeSilentClose(sink,close);
        sink.on("error",stop).on("close",close).on("finish",finish);
      },
      write(chunk) {
        if (!sink.writableObjectMode && isBufferSource(chunk)) chunk = Buffer.from(chunk);
        const op = pending = Promise.withResolvers();
        try {
          sink.write(chunk,err => {
            if (pending === op) pending = undefined;
            if (err) op.reject(err);
            else op.resolve();
          });
        } catch (e) { stop(e); }
        return op.promise;
      },
      close() {
        closing = true;
        const op = pending = Promise.withResolvers();
        sink.end();
        return op.promise;
      },
      abort(reason) { sink.destroy(reason); }
    },{highWaterMark:sink.writableHighWaterMark});
  };
  Duplex.toWeb = (duplex,opts = {}) => {
    check(duplex,Duplex,"duplex");
    options(opts);
    if (opts.type !== undefined)
      proc.emitWarning("Passing 'options.type' to Duplex.toWeb() is deprecated. To specify the ReadableStream type, use 'options.readableType'.",
        "DeprecationWarning","DEP0201");
    const readable = Readable.toWeb(duplex,{...opts, type:opts.readableType ?? opts.type});
    return {readable,writable:Writable.toWeb(duplex)};
  };

  // Each adapter owns exactly one reader or writer for its lifetime.
  // A pending read or write must settle before advancing that Node queue.
  function fromWeb(Cls, readSide, writeSide, opts = {}) {
    options(opts);
    const duplex = Cls === Duplex;
    if (Cls !== Writable && !web.isReadableStream(readSide)) throw invalid(duplex ? "pair.readable" : "readableStream");
    if (Cls !== Readable && !web.isWritableStream(writeSide)) throw invalid(duplex ? "pair.writable" : "writableStream");
    if (readSide?.locked || writeSide?.locked) throw locked();
    let reader, writer, readEnd = false, writeEnd = false;
    const config = {...opts};
    if (duplex) config.allowHalfOpen ??= false;
    // Acquire the Web locks before an already-aborted signal can cancel them.
    delete config.signal;
    if (readSide) config.read = function () {
      reader.read().then(({value,done}) => {
        if (this.destroyed) return;
        if (done) { readEnd = true; this.push(null); return; }
        if (!this.readableObjectMode && typeof value !== "string") {
          if (!ArrayBuffer.isView(value)) throw invalid("chunk");
          if (!Buffer.isBuffer(value)) value = Buffer.from(value.buffer,value.byteOffset,value.byteLength);
        }
        if (value === null) throw Object.assign(new TypeError("Invalid null chunk"),{code:"ERR_STREAM_NULL_VALUES"});
        this.push(value);
      }).catch(err => this.destroy(err));
    };
    if (writeSide) {
      const send = async (target,chunk) => {
        await writer.ready;
        if (!target.destroyed) await writer.write(chunk);
      };
      config.write = function (chunk,enc,done) {
        send(this,chunk).then(() => done(),done);
      };
      config.writev = function (entries,done) {
        const batch = async () => {
          for (const entry of entries) await send(this,entry.chunk);
        };
        batch().then(() => done(),done);
      };
      config.final = done => {
        writeEnd = true;
        writer.close().then(() => done(),done);
      };
    }
    config.destroy = (err,done) => {
      const tasks = [];
      if (reader && !readEnd) tasks.push(reader.cancel(err));
      if (writer && !writeEnd) tasks.push(writer.abort(err));
      Promise.allSettled(tasks).then(results => {
        const failed = results.find(r => r.status === "rejected");
        done(err || failed?.reason);
      });
    };
    const node = new Cls(config);
    const fail = err => node.destroy(err);
    if (readSide) {
      reader = readSide.getReader();
      reader.closed.catch(fail);
    }
    if (writeSide) {
      writer = writeSide.getWriter();
      writer.closed.catch(fail);
    }
    if (opts.signal) stream.addAbortSignal(opts.signal,node);
    return node;
  }
  Readable.fromWeb = (source,opts) => fromWeb(Readable,source,null,opts);
  Writable.fromWeb = (sink,opts) => fromWeb(Writable,null,sink,opts);
  Duplex.fromWeb = (pair,opts) => fromWeb(Duplex,pair?.readable,pair?.writable,opts);
}
