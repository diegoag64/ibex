// @ref LLP 0019.003#45-worker-threads — one graph format for standalone
// structuredClone, worker startup and messages. Only the latter two cross VMs.
export function init(host, handle, web) {
  const {QuotaExceededError, DOMException, Array, ArrayBuffer, BigInt, Map, Set, Object, RegExp, Error,
    Promise, WeakRef, WeakSet, WeakMap, Number, Boolean, Symbol, String, Uint8Array, TypeError} = globalThis;
  const ctx = handle?._ctx || {
    fileHandles:new WeakSet(), untransferable:new WeakSet(),
    viewType:Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype),Symbol.toStringTag).get,
  };
  const {proc, viewType, fileHandles, untransferable} = ctx;
  const env = proc?.env;
  const {structuredClone:copyBuffer, SharedArrayBuffer, Blob, File, ReadableStream, WritableStream, TransformStream, Date, URL, URLSearchParams} = globalThis;
  const quota = handle && Object.getOwnPropertyDescriptor(QuotaExceededError.prototype, "quota").get;
  const requested = handle && Object.getOwnPropertyDescriptor(QuotaExceededError.prototype, "requested").get;
  const detach = ArrayBuffer.prototype.transfer;
  const detached = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,"detached").get;
  const resizable = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,"resizable").get;
  const maximum = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,"maxByteLength").get;
  let ports;
  const uncloneable = new WeakSet();
  function cloneError(message) { return new DOMException(message, "DataCloneError"); }
  function object(value) { return value !== null && (typeof value === "object" || typeof value === "function"); }

  // @ref LLP 0019.003#45-worker-threads — marking is local to a
  // realm. A live transfer subscribes once without detaching the source.
  const marked = new WeakSet();
  const Controller = globalThis.AbortController;
  const aborted = handle && Object.getOwnPropertyDescriptor(AbortSignal.prototype,"aborted").get;
  const reason = handle && Object.getOwnPropertyDescriptor(AbortSignal.prototype,"reason").get;
  const remove = handle && EventTarget.prototype.removeEventListener;
  const cleanup = handle && new FinalizationRegistry(weak => weak.deref()?.close());
  ctx.signalTransfers = {
    transferableAbortController() {
      const controller = new Controller();
      marked.add(controller.signal);
      return controller;
    },
    transferableAbortSignal(signal) {
      try { aborted.call(signal); }
      catch {
        throw Object.assign(new TypeError('The "signal" argument must be an instance of AbortSignal'),
          {code:"ERR_INVALID_ARG_TYPE"});
      }
      marked.add(signal);
      return signal;
    },
  };
  function relay(port, weak) {
    function send() {
      const signal = weak.deref();
      try { if (signal) port.postMessage(reason.call(signal)); }
      finally { port.close(); }
    }
    port.once("close",() => {
      cleanup.unregister(port);
      const signal = weak.deref();
      if (signal) remove.call(signal,"abort",send);
    });
    port.unref();
    return send;
  }
  function forward(signal, port) {
    const send = relay(port,new WeakRef(signal));
    cleanup.register(signal,new WeakRef(port),port);
    // A later getter in the packet may have aborted an earlier signal.
    if (aborted.call(signal)) send();
    else ports.listenerAccess.watchAbort(signal,send);
  }
  function receive(port, deliver) {
    port.once("message",value => {
      try { deliver(value); } finally { port.close(); }
    });
    port.once("close",() => cleanup.unregister(port));
    port.unref();
  }
  function bridgeSignal(signal,local,ids,movedPorts,links) {
    const {port1,port2} = ports.channel();
    if (local) {
      forward(signal,port1);
      return port2;
    }
    const id = ports.owned.get(port2);
    ids.push(id);
    movedPorts.push(port2);
    links.push(success => {
      if (success) forward(signal,port1);
      else { port1.close(); port2.close(); }
    });
    return id;
  }

  function transferList(value) {
    if (value == null) return;
    const options = typeof value === "object" && value[Symbol.iterator] === undefined;
    const list = options ? value.transfer : value;
    if (list === undefined || Array.isArray(list)) return list;
    if (list && typeof list === "object" && typeof list[Symbol.iterator] === "function") {
      const iterator = list[Symbol.iterator]();
      if (typeof iterator?.next === "function") return {[Symbol.iterator]() { return iterator; }};
    }
    const arg = options ? "options.transfer" : "transferList";
    throw Object.assign(new TypeError("Optional " + arg + " argument must be an iterable"),{code:"ERR_INVALID_ARG_TYPE"});
  }

  function checkBuffer(item) {
    try { if (!detached.call(item)) return; } catch {}
    throw cloneError("Cannot transfer object of unsupported type");
  }
  function copyLocal(buffer) {
    if (!(buffer instanceof ArrayBuffer) || !resizable.call(buffer)) return copyBuffer(buffer);
    const bytes = new Uint8Array(buffer);
    const copy = new ArrayBuffer(bytes.byteLength,{maxByteLength:maximum.call(buffer)});
    new Uint8Array(copy).set(bytes);
    return copy;
  }
  function invalid(message) {
    return Object.assign(new TypeError("Failed to execute 'structuredClone': " + message),
      {code:"ERR_INVALID_ARG_TYPE"});
  }

  // Acquire synchronously. Release the source reader before publishing EOF,
  // so a consumer finishing iteration can immediately read the drained source.
  function moveStream(stream) {
    const pair = web.transformEnds(stream);
    if (pair) return web.joinTransform(moveStream(pair[0]), moveStream(pair[1]));
    if (web.isReadableStream(stream)) {
      const reader = new ReadableStreamDefaultReader(stream);
      return new ReadableStream({
        async pull(controller) {
          try {
            const item = await reader.read();
            if (item.done) {
              reader.releaseLock();
              controller.close();
            } else {
              controller.enqueue(structuredClone(item.value));
            }
          } catch (error) {
            reader.cancel(error).catch(() => {});
            reader.releaseLock();
            throw error;
          }
        },
        cancel(reason) {
          const done = reader.cancel(reason);
          reader.releaseLock();
          return done;
        }
      });
    }
    const bridge = new TransformStream({
      transform(chunk, controller) { controller.enqueue(structuredClone(chunk)); }
    });
    bridge.readable.pipeTo(stream).catch(() => {});
    return bridge.writable;
  }

  function streamEnds(item) {
    if (web?.isReadableStream(item) || web?.isWritableStream(item)) return [item];
    return web?.transformEnds(item);
  }

  // @ref LLP 0019.003#45-worker-threads — each pull admits one chunk.
  // Only use of the received stream keeps its event loop alive.
  const PULL = 0, CHUNK = 1, END = 2, FAILURE = 3;
  function streamLink(port, readable, origin = false) {
    let done = false, controller, pending, demand = false;
    function wake() {
      pending?.resolve();
      pending = undefined;
    }
    function finish(kind, value) {
      if (done) return;
      done = true;
      try {
        if (kind !== undefined) {
          try { port.postMessage([kind,value]); }
          catch (err) {
            port.postMessage([FAILURE,cloneError("Cannot transfer stream error")]);
            throw err;
          }
        }
      } finally {
        wake();
        port.close();
      }
    }
    function fail(err) {
      if (done) return;
      controller.error(err);
      pending?.reject(err);
      finish();
    }
    function start(ctrl) {
      controller = ctrl;
      port.on("messageerror",fail);
      port.once("close",() => fail(new TypeError("Stream transfer channel closed")));
      port.on("message",message => {
        if (done || !Array.isArray(message)) return;
        const [kind,value] = message;
        if (kind === FAILURE) return fail(value);
        if (readable) {
          if (kind === END) { ctrl.close(); finish(); }
          else if (kind === CHUNK) { ctrl.enqueue(value); wake(); }
        } else if (kind === PULL) {
          demand = true;
          wake();
        }
      });
      port.unref();
    }
    if (readable) return new ReadableStream({
      start,
      pull() {
        if (!origin) port.ref();
        return new Promise((resolve,reject) => {
          pending = {resolve,reject};
          port.postMessage([PULL]);
        });
      },
      cancel(reason) { finish(FAILURE,reason); },
    }, {highWaterMark:origin ? 1 : 0});
    return new WritableStream({
      start(ctrl) {
        start(ctrl);
        ctrl.signal.addEventListener("abort",wake,{once:true});
      },
      async write(chunk, ctrl) {
        if (!origin) port.ref();
        if (!demand) await new Promise((resolve,reject) => { pending = {resolve,reject}; });
        if (ctrl.signal.aborted) throw ctrl.signal.reason;
        demand = false;
        try { port.postMessage([CHUNK,chunk]); }
        catch (err) {
          finish(FAILURE,cloneError("Cannot transfer stream chunk"));
          throw err;
        }
      },
      close() { finish(END); },
      abort(reason) { finish(FAILURE,reason); },
    });
  }
  function bridgeStream(stream, used, ids, movedPorts, links) {
    const {port1,port2} = ports.channel();
    const id = ports.owned.get(port2);
    if (used) {
      ids.push(id);
      movedPorts.push(port2);
    }
    links.push(success => {
      if (!success) { port1.close(); port2.close(); return; }
      const read = web.isReadableStream(stream);
      const other = streamLink(port1,!read,true);
      const src = read ? stream : other, dst = read ? other : stream;
      ReadableStream.prototype.pipeTo.call(src,dst).catch(() => {});
      if (!used) port2.close();
    });
    return id;
  }

  // One flat stream of scalars and buffer owners. Assign a graph index before
  // visiting children so references can point back to their enclosing object.
  const UNDEFINED=0, NULL=1, BOOL=2, NUMBER=3, TEXT=4, BIG=5, BACK=6,
    ARRAY=7, RECORD=8, MAP=9, SET=10, DATE=11, REGEXP=12, ERROR=13, BINARY=14, VIEW=15, PORT=16,
    EXCEPTION=17, BLOB=18, FILE=19, STREAM=20, BOX=21, ADDRESS=22, BLOCK_LIST=23, WASM=24, READABLE=25, WRITABLE=26, TRANSFORM=27,
    HANDLE=28, QUOTA=29, SETTLED_SIGNAL=30, LIVE_SIGNAL=31, TCP_HANDLE=32;
  function pack(value, transfer, local, source, includePorts) {
    const fields = [], ids = [], buffers = [], movedPorts = [], fileMoves = [];
    const files = new Map(), signals = new Map(), tcp = new Map(), tcpMoves = [];
    const seen = new Map(), moved = new Set(), streams = new Map(), ends = new Set();
    for (const entry of transfer || []) {
      const item = ports.unwrap(entry);
      if (local && !object(item)) throw invalid("transfer in Options[" + moved.size + "] is not an object.");
      if (host.isProxy(item)) throw cloneError("Found invalid object in transferList");
      const port = ports && item instanceof ports.MessagePort;
      if (moved.has(item)) throw cloneError("Transfer list contains duplicate " +
        (port ? "MessagePort" : files.has(item) ? "FileHandle" : ctx.netTransfer?.type(item) || "ArrayBuffer"));
      if (untransferable.has(item)) throw cloneError("Cannot transfer object of unsupported type");
      if (port) {
        if (!ports.owned.has(item)) throw cloneError("MessagePort in transfer list is already detached");
        const id = ports.owned.get(item);
        if (id === source) throw cloneError("Transfer list contains source port");
        ids.push(id);
        movedPorts.push(item);
      } else if (fileHandles.has(item)) {
        fileHandles.transferable(item);
        files.set(item, -1);
      } else if (ctx.netTransfer?.type(item)) {
        ctx.netTransfer.check(item);
        tcp.set(item,-1);
      } else if (item instanceof ArrayBuffer) {
        checkBuffer(item);
        buffers.push(item);
      } else if (!marked.has(item)) {
        const parts = streamEnds(item);
        if (!parts) throw cloneError("Found invalid object in transferList");
        for (const end of parts) {
          if (web.isLocked(end) || ends.has(end)) throw cloneError("Cannot transfer a locked stream");
          ends.add(end);
        }
        streams.set(item, -1);
      }
      moved.add(item);
    }
    const slots = new Map();
    function encode(x) {
      if (x === undefined) return fields.push(UNDEFINED);
      if (x === null) return fields.push(NULL);
      if (typeof x === "boolean") return fields.push(BOOL, x ? 1 : 0);
      if (typeof x === "number") return fields.push(NUMBER, x);
      if (typeof x === "string") return fields.push(TEXT, x);
      if (typeof x === "bigint") return fields.push(BIG, String(x));
      if (typeof x === "symbol") throw cloneError(String(x) + " could not be cloned.");
      // @ref LLP 0019.003#63-script-contexts — reject actual user proxies,
      // but use the owner's type for a reference returned by node:vm.
      let proxy = host.isProxy(x) && x !== env;
      if (proxy) {
        const port = ports.unwrap(x);
        if (port !== x) { x = port; proxy = false; }
      }
      const ref = proxy ? ctx.contextReference?.(x) : undefined;
      if (typeof x !== "object" || (proxy ? !ref?.cloneable :
          x instanceof Promise || x instanceof WeakMap || x instanceof WeakSet || x instanceof WeakRef))
        throw cloneError("Value could not be cloned");
      if (seen.has(x)) return fields.push(BACK, seen.get(x));
      seen.set(x, seen.size);
      if (marked.has(x)) {
        if (!moved.has(x)) throw cloneError("Object that needs transfer was found in message but not listed in transferList");
        if (aborted.call(x)) {
          fields.push(SETTLED_SIGNAL);
          encode(reason.call(x));
        } else {
          signals.set(x,fields.length + 1);
          fields.push(LIVE_SIGNAL,0);
        }
      } else if (fileHandles.has(x)) {
        if (!files.has(x)) throw cloneError("Object that needs transfer was found in message but not listed in transferList");
        files.set(x, fields.length + 1);
        fields.push(HANDLE, 0);
      } else if (ctx.netTransfer?.type(x)) {
        if (!tcp.has(x)) throw cloneError("Object that needs transfer was found in message but not listed in transferList");
        ctx.netTransfer.check(x);
        tcp.set(x,fields.length + 1);
        fields.push(TCP_HANDLE,0);
        encode(ctx.netTransfer.describe(x));
      } else if (x instanceof ArrayBuffer || (SharedArrayBuffer && x instanceof SharedArrayBuffer)) {
        if (!handle && !(x instanceof ArrayBuffer)) throw cloneError("Shared memory requires a worker");
        if (x instanceof ArrayBuffer) checkBuffer(x);
        if (local && moved.has(x)) slots.set(x, fields.length + 1);
        fields.push(BINARY, local && !moved.has(x) ? copyLocal(x) : x);
      } else if (ArrayBuffer.isView(x)) {
        if (x.buffer instanceof ArrayBuffer) checkBuffer(x.buffer);
        const name = viewType.call(x) ?? "DataView";
        fields.push(VIEW, name, x.byteOffset, name === "DataView" ? x.byteLength : x.length);
        encode(x.buffer);
      } else if (ctx.wasmClone?.modules.has(x)) {
        fields.push(WASM,x);
      } else if (ctx.wasmClone?.forbidden(x)) {
        throw cloneError("WebAssembly object could not be cloned");
      } else if (ctx.netClone?.addresses.has(x)) {
        const data = ctx.netClone.addresses.get(x);
        fields.push(ADDRESS, data.address, data.family, data.port, data.flowlabel);
      } else if (ctx.netClone?.lists.has(x)) {
        fields.push(BLOCK_LIST, ctx.netClone.exportList(x, local));
      } else if (ref ? ref.collection === 1 : x instanceof Map) {
        // Snapshot entries before a nested getter can change the collection.
        const entries = Array.from(Map.prototype.entries.call(ref ? ref.snapshot() : x));
        fields.push(MAP, entries.length);
        for (const [k,v] of entries) { encode(k); encode(v); }
      } else if (ref ? ref.collection === 2 : x instanceof Set) {
        const items = Array.from(Set.prototype.values.call(ref ? ref.snapshot() : x));
        fields.push(SET, items.length);
        for (const v of items) encode(v);
      } else if (x instanceof Date) fields.push(DATE, Date.prototype.getTime.call(x));
      else if (x instanceof RegExp) fields.push(REGEXP, x.source, x.flags);
      else if (x instanceof Number || x instanceof String || x instanceof Boolean || x instanceof BigInt) {
        const type = x instanceof Number ? Number : x instanceof String ? String :
          x instanceof Boolean ? Boolean : BigInt;
        fields.push(BOX);
        encode(type.prototype.valueOf.call(x));
      } else if (x instanceof Symbol || x instanceof URL || x instanceof URLSearchParams ||
                 web?.isUncloneable(x) || (!Array.isArray(x) && uncloneable.has(x)))
        throw cloneError("Value could not be cloned");
      else if (ports && x instanceof ports.MessagePort) {
        if (!moved.has(x)) throw cloneError("Object that needs transfer was found in message but not listed in transferList");
        fields.push(PORT, ports.owned.get(x));
      } else if (streams.has(x)) {
        streams.set(x, fields.length + 1);
        if (local) fields.push(STREAM,null);
        else if (web.isReadableStream(x)) fields.push(READABLE,0);
        else if (web.isWritableStream(x)) fields.push(WRITABLE,0);
        else fields.push(TRANSFORM,0,0);
      } else if (streamEnds(x)) {
        throw cloneError("Stream must be transferred");
      } else if (web?.isBlob(x)) {
        const file = web.isFile(x);
        fields.push(file ? FILE : BLOB, web.copyBlob(x,local), x.type);
        if (file) fields.push(x.name,x.lastModified);
      } else if (QuotaExceededError && x instanceof QuotaExceededError && host.isNativeError(x)) {
        fields.push(QUOTA, String(x.message), String(x.stack || ""));
        // Numeric fields in a worker packet cannot represent null directly.
        encode(quota.call(x));
        encode(requested.call(x));
      } else if (x instanceof DOMException && host.isNativeError(x)) {
        fields.push(EXCEPTION, String(x.name), String(x.message), String(x.stack || ""));
      } else if (x instanceof Error && host.isNativeError(x)) {
        fields.push(ERROR, String(x.name), String(x.message), String(x.stack || ""), "cause" in x ? 1 : 0);
        if ("cause" in x) encode(x.cause);
      } else {
        if (Array.isArray(x)) fields.push(ARRAY,x.length);
        else fields.push(RECORD);
        const count = fields.length;
        fields.push(0);
        for (const k of Object.keys(x)) {
          if (!Object.hasOwn(x,k)) continue;
          fields[count]++;
          fields.push(k);
          encode(x[k]);
        }
      }
    }
    if (ctx.walkContextGraph) ctx.walkContextGraph(encode,value);
    else encode(value);
    if (includePorts) for (const port of movedPorts) encode(port);
    // Enumeration can run getters, which may themselves transfer an item.
    // Recheck all senders before consuming the first one.
    for (const b of buffers) checkBuffer(b);
    for (const port of movedPorts)
      if (!ports.owned.has(port)) throw cloneError("MessagePort in transfer list is already detached");
    for (const end of ends) if (web.isLocked(end)) throw cloneError("Cannot transfer a locked stream");
    // @ref LLP 0019.003#45-worker-threads — a local clone keeps the table
    // entry. Cross-VM sends replace each slot with a packet-owned file.
    for (const [file,slot] of files) {
      const fd = fileHandles.transferable(file);
      if (!local) fileMoves.push(fd,slot);
      else if (slot >= 0) fields[slot] = fd;
    }
    for (const [item,slot] of tcp) {
      const id = ctx.netTransfer.check(item);
      if (!local) tcpMoves.push(id,slot);
      else if (slot >= 0) fields[slot] = id;
    }
    const links = [];
    for (const [signal,slot] of signals)
      fields[slot] = bridgeSignal(signal,local,ids,movedPorts,links);
    if (local) {
      for (const b of buffers) {
        const copy = detach.call(b);
        if (slots.has(b)) fields[slots.get(b)] = copy;
      }
      for (const [stream, slot] of streams) {
        const copy = moveStream(stream);
        if (slot >= 0) fields[slot] = copy;
      }
      for (const port of movedPorts) ports.move(port,seen.has(port));
      for (const [file,slot] of files) fileHandles.detach(file,slot < 0);
      for (const [item,slot] of tcp) ctx.netTransfer.moved(item,slot);
    } else {
      for (const [stream,slot] of streams) {
        let index = slot;
        for (const end of streamEnds(stream)) {
          const id = bridgeStream(end,slot >= 0,ids,movedPorts,links);
          if (slot >= 0) fields[index++] = id;
        }
      }
    }
    return {fields, ids, buffers, movedPorts, links, files, fileMoves, tcp, tcpMoves};
  }

  const views = {DataView, Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array,
    Int32Array, Uint32Array, Float16Array, Float32Array, Float64Array,
    BigInt64Array:globalThis.BigInt64Array, BigUint64Array:globalThis.BigUint64Array};
  const errors = {Error, TypeError, RangeError, ReferenceError, SyntaxError, URIError, EvalError};
  function decode(fields, transfers, endpoints) {
    let i = 0;
    const refs = [], implicitPorts = [];
    function endpoint() {
      const port = ports.create(fields[i++]);
      implicitPorts.push(port);
      return port;
    }
    function read() {
      const tag = fields[i++];
      switch (tag) {
        case UNDEFINED: return undefined;
        case NULL: return null;
        case BOOL: return !!fields[i++];
        case NUMBER: case TEXT: return fields[i++];
        case BIG: return BigInt(fields[i++]);
        case BACK: return refs[fields[i++]];
      }
      const index = refs.length;
      refs.push(null);
      let out;
      if (endpoints && tag === PORT) {
        const port = endpoints.get(fields[i++]);
        if (!port) throw cloneError("Unknown transferred port");
        return refs[index] = port;
      }
      if (endpoints && tag > EXCEPTION && tag !== BOX)
        throw cloneError("Message needs a host object");
      if (tag === BINARY || tag === STREAM) out = fields[i++];
      else if (tag === LIVE_SIGNAL || tag === SETTLED_SIGNAL) {
        const {signal,deliver} = ports.listenerAccess.follow();
        marked.add(signal);
        refs[index] = out = signal;
        if (tag === SETTLED_SIGNAL) deliver(read());
        else {
          const port = typeof fields[i] === "number" ? endpoint() : fields[i++];
          cleanup.register(signal,new WeakRef(port),port);
          receive(port,deliver);
        }
      }
      else if (tag === HANDLE) out = fileHandles.receive(fields[i++]);
      else if (tag === TCP_HANDLE) {
        const id = fields[i++], info = read();
        info.id = id;
        out = ctx.netTransfer.receive(info,info.server,info.options);
      }
      else if (tag === READABLE || tag === WRITABLE) out = streamLink(endpoint(),tag === READABLE);
      else if (tag === TRANSFORM) out = web.joinTransform(streamLink(endpoint(),true),streamLink(endpoint(),false));
      else if (tag === WASM) {
        const wasm = ctx.wasmClone, token = fields[i++];
        out = wasm.modules.has(token) ? wasm.copy(token) : wasm.receive(token);
      }
      else if (tag === ADDRESS) {
        const {SocketAddress} = ctx.modules["node:net"];
        out = new SocketAddress({address:fields[i++],family:fields[i++],port:fields[i++],flowlabel:fields[i++]});
      }
      else if (tag === BLOCK_LIST) out = ctx.netClone.importList(fields[i++]);
      else if (tag === BOX) out = Object(read());
      else if (tag === PORT) out = ports.create(fields[i++]);
      else if (tag === QUOTA) {
        const message = fields[i++], stack = fields[i++], quota = read(), requested = read();
        const options = Object.create(null);
        if (quota !== null) options.quota = quota;
        if (requested !== null) options.requested = requested;
        out = new QuotaExceededError(message, options);
        out.stack = stack;
      }
      else if (tag === EXCEPTION) {
        const name = fields[i++];
        out = new DOMException(fields[i++],name);
        out.stack = fields[i++];
      } else if (tag === BLOB || tag === FILE) {
        const bytes = fields[i++], type = fields[i++];
        out = tag === BLOB ? new Blob([bytes],{type}) :
          new File([bytes],fields[i++],{type,lastModified:fields[i++]});
      } else if (tag === VIEW) {
        const type = fields[i++], offset = fields[i++], length = fields[i++];
        if (!Object.hasOwn(views,type)) throw cloneError("Invalid view type");
        out = new views[type](read(), offset, length);
      } else if (tag === DATE) out = new Date(fields[i++]);
      else if (tag === REGEXP) out = new RegExp(fields[i++],fields[i++]);
      else if (tag === ERROR) {
        const name = fields[i++], Ctor = Object.hasOwn(errors,name) ? errors[name] : Error;
        refs[index] = out = new Ctor(fields[i++]);
        out.stack = fields[i++];
        if (fields[i++]) out.cause = read();
      } else {
        refs[index] = out = tag === ARRAY ? new Array(fields[i++]) : tag === MAP ? new Map()
          : tag === SET ? new Set() : {};
        const size = fields[i++];
        for (let n = 0; n < size; n++) {
          if (tag === MAP) out.set(read(), read());
          else if (tag === SET) out.add(read());
          else {
            const k = fields[i++], value = read();
            Object.defineProperty(out,k,{value,enumerable:true,writable:true,configurable:true});
          }
        }
      }
      return refs[index] = out;
    }
    const value = read();
    if (transfers) {
      while (i < fields.length) transfers.push(read());
      // Node lists explicit ports before internal endpoints.
      for (const port of implicitPorts) transfers.push(port);
    }
    return value;
  }

  function structuredClone(value, options) {
    if (__ibex_argc() === 0) throw Object.assign(new TypeError("The value argument must be specified"),
      {code:"ERR_MISSING_ARGS"});
    if (options != null && !object(options)) throw invalid("Options cannot be converted to a dictionary");
    const list = options?.transfer;
    if (list === undefined) return decode(pack(value,undefined,true).fields);
    const iterator = object(list) && list[Symbol.iterator];
    if (typeof iterator !== "function") throw invalid("transfer in Options cannot be converted to sequence.");
    const transfer = {[Symbol.iterator]() { return iterator.call(list); }};
    return decode(pack(value,transfer,true).fields);
  }

  // @ref LLP 0019.003#63-script-contexts — send ordinary graphs in
  // one crossing. A context only assigns local indices to its wrappers.
  if (!handle) return (kindOf,MessagePort,owned) => {
    ports = {MessagePort, owned, unwrap:x => x};
    host = {isProxy:x => kindOf(x) === -1, isNativeError:x => x instanceof Error};
    uncloneable.add(globalThis);
    return {decode,pack,transferList};
  };
  ctx.attachPorts = hooks => {
    ports = hooks;
    return {pack, decode, transferList, untransferable, uncloneable, errors};
  };
  return structuredClone;
}
