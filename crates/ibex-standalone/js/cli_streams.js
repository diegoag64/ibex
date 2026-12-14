// @ref LLP 0019.003#47-node-and-web-streams — share WebCore's branded
// streams and the ordinary Node queues. Only explicit consumers collect a body.
export function init(host, handle, web) {
  const ctx = handle._ctx;
  const {Buffer, proc, modules} = ctx;
  const stream = modules["node:stream"];
  const {Readable, Writable, Duplex} = stream;
  const invalid = name => Object.assign(new TypeError("Invalid " + name),{code:"ERR_INVALID_ARG_TYPE"});
  const locked = () => Object.assign(new TypeError("Invalid state: stream is locked"),{code:"ERR_INVALID_STATE"});
  const premature = () => Object.assign(new Error("Premature close"),{code:"ERR_STREAM_PREMATURE_CLOSE"});
  const aborted = signal => Object.assign(new Error("The operation was aborted"),
    {name:"AbortError", code:"ABORT_ERR", cause:signal.reason});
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
  async function collect(input) {
    const parts = [];
    for await (const chunk of iterable(input)) parts.push(chunk);
    return parts;
  }
  async function blob(input) {
    if (!globalThis.Blob) throw Object.assign(new Error("Blob requires Web support"),{code:"ERR_METHOD_NOT_IMPLEMENTED"});
    return new Blob(await collect(input));
  }
  async function arrayBuffer(input) {
    if (globalThis.Blob) return (await blob(input)).arrayBuffer();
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
        const result = i ? stage(stages[i-1],options) : stage(options);
        if (i) graph.consumes.add(i);
        if (i === last && result?.then) {
          const sink = stages[i] = new stream.PassThrough({objectMode:true});
          Promise.resolve(result).then(value => {
            if (!sink.destroyed) { graph.value = value; sink.end(value); }
          },err => sink.destroy(err));
        } else stages[i] = Readable.from(result);
      } else if (web?.isReadableStream(stage)) {
        stages[i] = Readable.fromWeb(stage,bridge);
      } else if (web?.isWritableStream(stage)) {
        stages[i] = Writable.fromWeb(stage,bridge);
        if (i === last) graph.destination = stage;
      } else if (web?.isWritableStream(stage?.writable) && web.isReadableStream(stage.readable)) {
        stages[i] = Duplex.fromWeb(stage,bridge);
        if (i === last) graph.destination = stage;
      } else if (!i && !stage?.pipe) stages[i] = Readable.from(stage);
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
    let controller, ended = false;
    function stop(err) {
      if (ended) return;
      ended = true;
      source.off("data",data).off("error",stop).off("end",end).off("close",close);
      if (err) controller.error(err);
      else controller.close();
    }
    const end = () => stop();
    const close = () => stop(source.errored || (!source.readableEnded && premature()));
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
        source.on("error",stop).on("end",end).on("close",close).on("data",data);
      },
      pull() { if (!ended) source.resume(); },
      cancel(reason) {
        if (ended) return;
        ended = true;
        source.off("data",data).off("end",end);
        source.once("close",() => source.off("error",stop).off("close",close));
        source.destroy(reason);
      }
    },strategy);
  };

  Writable.toWeb = sink => {
    check(sink,Writable,"streamWritable");
    let controller, ended = false, closing = false, pending;
    const stop = err => {
      if (ended) return;
      ended = true;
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
