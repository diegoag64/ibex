// @ref LLP 0019.003#45-worker-threads — one graph format for standalone
// structuredClone, worker startup and messages. Only the latter two cross VMs.
export function init(host, handle, web) {
  const {proc, viewType} = handle._ctx;
  const env = proc.env;
  const {structuredClone:copyBuffer, SharedArrayBuffer, Blob, File, TransformStream, Date} = globalThis;
  const detach = ArrayBuffer.prototype.transfer;
  const detached = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,"detached").get;
  const resizable = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,"resizable").get;
  const maximum = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,"maxByteLength").get;
  let ports;
  const uncloneable = new WeakSet(), untransferable = new WeakSet();
  function cloneError(message) { return new DOMException(message, "DataCloneError"); }
  function object(value) { return value !== null && (typeof value === "object" || typeof value === "function"); }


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

  // One flat stream of scalars and buffer owners. Assign a graph index before
  // visiting children so references can point back to their enclosing object.
  const UNDEFINED=0, NULL=1, BOOL=2, NUMBER=3, TEXT=4, BIG=5, BACK=6,
    ARRAY=7, RECORD=8, MAP=9, SET=10, DATE=11, REGEXP=12, ERROR=13, BINARY=14, VIEW=15, PORT=16,
    EXCEPTION=17, BLOB=18, FILE=19, STREAM=20, BOX=21, ADDRESS=22, BLOCK_LIST=23;
  function pack(value, transfer, local, source, includePorts) {
    const fields = [], ids = [], buffers = [], movedPorts = [];
    const seen = new Map(), moved = new Set(), streams = new Map(), ends = new Set();
    for (const item of transfer || []) {
      if (local && !object(item)) throw invalid("transfer in Options[" + moved.size + "] is not an object.");
      if (host.isProxy(item)) throw cloneError("Found invalid object in transferList");
      const port = ports && item instanceof ports.MessagePort;
      if (moved.has(item)) throw cloneError("Transfer list contains duplicate " +
        (port ? "MessagePort" : "ArrayBuffer"));
      if (untransferable.has(item)) throw cloneError("Cannot transfer object of unsupported type");
      if (port) {
        if (!ports.owned.has(item)) throw cloneError("MessagePort in transfer list is already detached");
        const id = ports.owned.get(item);
        if (id === source) throw cloneError("Transfer list contains source port");
        ids.push(id);
        movedPorts.push(item);
      } else if (item instanceof ArrayBuffer) {
        checkBuffer(item);
        buffers.push(item);
      } else {
        const parts = local && streamEnds(item);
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
      if (typeof x !== "object" || (x !== env && host.isProxy(x)) ||
          x instanceof Promise || x instanceof WeakMap || x instanceof WeakSet || x instanceof WeakRef)
        throw cloneError("Value could not be cloned");
      if (seen.has(x)) return fields.push(BACK, seen.get(x));
      seen.set(x, seen.size);
      if (x instanceof ArrayBuffer || (SharedArrayBuffer && x instanceof SharedArrayBuffer)) {
        if (x instanceof ArrayBuffer) checkBuffer(x);
        if (local && moved.has(x)) slots.set(x, fields.length + 1);
        fields.push(BINARY, local && !moved.has(x) ? copyLocal(x) : x);
      } else if (ArrayBuffer.isView(x)) {
        if (x.buffer instanceof ArrayBuffer) checkBuffer(x.buffer);
        const name = viewType.call(x) ?? "DataView";
        fields.push(VIEW, name, x.byteOffset, name === "DataView" ? x.byteLength : x.length);
        encode(x.buffer);
      } else if (handle._ctx.netClone?.addresses.has(x)) {
        const data = handle._ctx.netClone.addresses.get(x);
        fields.push(ADDRESS, data.address, data.family, data.port, data.flowlabel);
      } else if (handle._ctx.netClone?.lists.has(x)) {
        fields.push(BLOCK_LIST, handle._ctx.netClone.exportList(x, local));
      } else if (x instanceof Map) {
        // Snapshot entries before a nested getter can change the collection.
        const entries = Array.from(Map.prototype.entries.call(x));
        fields.push(MAP, entries.length);
        for (const [k,v] of entries) { encode(k); encode(v); }
      } else if (x instanceof Set) {
        const items = Array.from(Set.prototype.values.call(x));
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
        fields.push(STREAM, null);
      } else if (streamEnds(x)) {
        throw cloneError("Stream must be transferred");
      } else if (web?.isBlob(x)) {
        const file = web.isFile(x);
        fields.push(file ? FILE : BLOB, web.copyBlob(x), x.type);
        if (file) fields.push(x.name,x.lastModified);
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
    encode(value);
    if (includePorts) for (const port of movedPorts) encode(port);
    // Enumeration can run getters, which may themselves transfer an item.
    // Recheck all senders before consuming the first one.
    for (const b of buffers) checkBuffer(b);
    for (const port of movedPorts)
      if (!ports.owned.has(port)) throw cloneError("MessagePort in transfer list is already detached");
    for (const end of ends) if (web.isLocked(end)) throw cloneError("Cannot transfer a locked stream");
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
    }
    return {fields, ids, buffers, movedPorts};
  }

  const views = {DataView, Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array,
    Int32Array, Uint32Array, Float16Array, Float32Array, Float64Array,
    BigInt64Array:globalThis.BigInt64Array, BigUint64Array:globalThis.BigUint64Array};
  const errors = {Error, TypeError, RangeError, ReferenceError, SyntaxError, URIError, EvalError};
  function decode(fields, transfers) {
    let i = 0;
    const refs = [];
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
      if (tag === BINARY || tag === STREAM) out = fields[i++];
      else if (tag === ADDRESS) {
        const {SocketAddress} = handle._ctx.modules["node:net"];
        out = new SocketAddress({address:fields[i++],family:fields[i++],port:fields[i++],flowlabel:fields[i++]});
      }
      else if (tag === BLOCK_LIST) out = handle._ctx.netClone.importList(fields[i++]);
      else if (tag === BOX) out = Object(read());
      else if (tag === PORT) out = ports.create(fields[i++]);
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
    if (transfers) while (i < fields.length) transfers.push(read());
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

  handle._ctx.attachPorts = hooks => {
    ports = hooks;
    return {pack, decode, untransferable, uncloneable};
  };
  return structuredClone;
}
