// @ref LLP 0019.003#32-binary-data — the public Node serializer uses version
// 15 records, with a separate host-object tag for Buffer and other views.
export function init(host, handle) {
  // @ref LLP 0019.003#63-script-contexts — scripts can replace globals
  // with proxies. The private transport must never call itself to encode a message.
  const {Array,ArrayBuffer,BigInt,Boolean,DataView,Date,Error,Map,Math,Number,Object,
    Promise,RegExp,Set,SharedArrayBuffer,String,Symbol,TypeError,Uint8Array,WeakMap,WeakRef,WeakSet} = globalThis;
  // A script context uses the codec privately without installing a CLI.
  const Buffer = handle ? handle._ctx.Buffer : host.bufferMod.Buffer;
  const views = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array,
    Int32Array, Uint32Array, Float32Array, Float64Array, DataView, Buffer,
    BigInt64Array, BigUint64Array, globalThis.Float16Array];
  const errors = {E:EvalError, R:RangeError, F:ReferenceError, S:SyntaxError, T:TypeError, U:URIError};
  const flagBits = "gimyus dv";

  function encode(root, ipc) {
    let bytes = Buffer.alloc(128), pos = 0;
    const ids = new Map();
    function reserve(n) {
      if (pos + n <= bytes.length) return;
      const next = Buffer.alloc(Math.max(pos + n, bytes.length * 2));
      next.set(bytes);
      bytes = next;
    }
    function byte(n) { reserve(1); bytes[pos++] = n; }
    function tag(c) { byte(c.charCodeAt(0)); }
    function uint(n) {
      while (n >= 128) { byte((n & 127) | 128); n >>>= 7; }
      byte(n);
    }
    function double(n) { reserve(8); bytes.writeDoubleLE(n, pos); pos += 8; }
    function block(raw) {
      uint(raw.length);
      reserve(raw.length);
      bytes.set(raw, pos);
      pos += raw.length;
    }
    function string(s) {
      let wide = false;
      for (let i = 0; i < s.length; i++) {
        if (s.charCodeAt(i) > 255) { wide = true; break; }
      }
      if (wide) {
        // V8 aligns the payload after the tag and byte length.
        let offset = pos + 2;
        for (let n = s.length * 2; n >= 128; n >>>= 7) offset++;
        if (offset & 1) byte(0);
      }
      tag(wide ? 'c' : '"');
      block(Buffer.from(s, wide ? "utf16le" : "latin1"));
    }
    function bigint(n) {
      const negative = n < 0n;
      let value = negative ? -n : n;
      const length = value === 0n ? 0 : Math.ceil(value.toString(16).length / 16) * 8;
      uint(length * 2 + (negative ? 1 : 0));
      for (let i = 0; i < length; i++) { byte(Number(value & 255n)); value >>= 8n; }
    }
    function properties(obj, keys, end) {
      let count = 0;
      for (const key of keys) {
        if (!Object.hasOwn(obj, key)) continue;
        const index = Number(key);
        write(index >>> 0 === index && index < 0xffffffff && String(index) === key ? index : key);
        write(obj[key]);
        count++;
      }
      tag(end);
      uint(count);
    }
    function write(value) {
      if (value === null) return tag("0");
      switch (typeof value) {
        case "undefined": return tag("_");
        case "boolean": return tag(value ? "T" : "F");
        case "string": return string(value);
        case "bigint": tag("Z"); return bigint(value);
        case "number":
          if ((value | 0) === value && !Object.is(value, -0)) {
            tag("I");
            return uint(((value << 1) ^ (value >> 31)) >>> 0);
          }
          tag("N"); return double(value);
        case "function": case "symbol": throw new Error(String(value) + " could not be cloned.");
      }
      if (ids.has(value)) { tag("^"); return uint(ids.get(value)); }
      ids.set(value, ids.size);
      // @ref LLP 0019.003#63-script-contexts — index the original
      // reference before materializing any entries that point back to it.
      const ref = handle?._ctx.contextReference?.(value);
      if (ref && !ref.cloneable) throw new Error("Object could not be cloned.");
      if (Array.isArray(value)) {
        const length = value.length, keys = Object.keys(value);
        const dense = length <= keys.length && keys.slice(0, length).every((k,i) => k === String(i));
        tag(dense ? "A" : "a");
        uint(length);
        if (dense) {
          for (let i = 0; i < length; i++) {
            if (Object.hasOwn(value,i)) write(value[i]);
            else tag("-");
          }
          properties(value, keys.slice(length), "$");
        } else properties(value, keys, "@");
        return uint(length);
      }
      if (ArrayBuffer.isView(value)) {
        const type = value.constructor === Buffer ? 10 : views.findIndex(C => C && value instanceof C);
        if (type < 0) throw new Error("Unknown array view");
        tag("\\");
        if (ipc) uint(0);
        uint(type);
        return block(new Uint8Array(value.buffer, value.byteOffset, value.byteLength));
      }
      const snapshot = ipc && handle._ctx.ipcPortSnapshot?.(value);
      if (snapshot) {
        tag("\\"); uint(1);
        return write(snapshot);
      }
      if (value instanceof ArrayBuffer) { tag("B"); return block(new Uint8Array(value)); }
      if (value instanceof Date) { tag("D"); return double(value.getTime()); }
      if (value instanceof RegExp) {
        tag("R"); string(value.source);
        let bits = 0;
        for (const flag of value.flags) bits |= 1 << flagBits.indexOf(flag);
        return uint(bits);
      }
      if (ref ? ref.collection : value instanceof Map || value instanceof Set) {
        const map = ref ? ref.collection === 1 : value instanceof Map;
        tag(map ? ";" : "'");
        const data = ref ? ref.snapshot() : value;
        const entries = Array.from((map ? Map.prototype.entries : Set.prototype.values).call(data));
        for (const item of entries) {
          if (map) { write(item[0]); write(item[1]); }
          else write(item);
        }
        tag(map ? ":" : ",");
        return uint(entries.length * (map ? 2 : 1));
      }
      if (value instanceof Error) {
        tag("r");
        for (const k of Object.keys(errors)) if (value.name === errors[k].name) tag(k);
        if (Object.hasOwn(value,"message")) { tag("m"); string(String(value.message)); }
        if (typeof value.stack === "string") { tag("s"); string(value.stack); }
        if (Object.hasOwn(value,"cause")) { tag("c"); write(value.cause); }
        return tag(".");
      }
      if (value instanceof Boolean) return tag(value.valueOf() ? "y" : "x");
      if (value instanceof Number) { tag("n"); return double(value.valueOf()); }
      if (value instanceof String) { tag("s"); return string(value.valueOf()); }
      if (value instanceof BigInt) { tag("z"); return bigint(value.valueOf()); }
      if (value instanceof Promise || value instanceof WeakMap || value instanceof WeakSet ||
          value instanceof WeakRef || value instanceof Symbol ||
          (typeof SharedArrayBuffer !== "undefined" && value instanceof SharedArrayBuffer))
        throw new Error("Object could not be cloned.");
      tag("o");
      properties(value, Object.keys(value), "{");
    }
    byte(255); uint(15);
    if (handle?._ctx.walkContextGraph) handle._ctx.walkContextGraph(write,root);
    else write(root);
    return Buffer.from(bytes.buffer, 0, pos);
  }

  function decode(input, ipc) {
    if (!ArrayBuffer.isView(input))
      throw Object.assign(new TypeError("Expected a buffer view"), {code:"ERR_INVALID_ARG_TYPE"});
    const bytes = Buffer.from(input.buffer, input.byteOffset, input.byteLength);
    let pos = 0;
    const refs = [];
    if (!handle) Object.setPrototypeOf(refs,null);
    function invalid() { throw new Error("Unable to deserialize cloned data."); }
    function take(n) {
      if (n > bytes.length - pos) invalid();
      pos += n;
      return pos - n;
    }
    function byte() { return bytes[take(1)]; }
    function uint() {
      let n = 0;
      for (let shift = 0; shift <= 28; shift += 7) {
        const b = byte();
        if (shift === 28 && b > 15) invalid();
        n |= (b & 127) << shift;
        if (b < 128) return n >>> 0;
      }
      invalid();
    }
    function peek() {
      while (bytes[pos] === 0) pos++;
      return String.fromCharCode(bytes[pos]);
    }
    function double() { return bytes.readDoubleLE(take(8)); }
    function bigint() {
      const bits = uint(), n = bits >>> 1, start = take(n);
      let value = 0n;
      for (let i = n - 1; i >= 0; i--) value = (value << 8n) | BigInt(bytes[start+i]);
      return (bits & 1) ? -value : value;
    }
    function remember(obj) { refs[refs.length] = obj; return obj; }
    function text() {
      const s = read();
      if (typeof s !== "string") invalid();
      return s;
    }
    function properties(obj, end) {
      let count = 0;
      while (peek() !== end) {
        const key = read();
        if ((typeof key !== "string" && typeof key !== "number") || Object.hasOwn(obj,key)) invalid();
        Object.defineProperty(obj,key,{value:read(), configurable:true, writable:true, enumerable:true});
        count++;
      }
      pos++;
      if (count !== uint()) invalid();
      return obj;
    }
    function readError() {
      const kind = peek(), C = errors[kind] || Error;
      if (C !== Error) pos++;
      const error = remember(new C());
      while (peek() !== ".") {
        const key = {m:"message", s:"stack", c:"cause"}[peek()];
        if (!key) invalid();
        pos++;
        Object.defineProperty(error, key, {
          value:key === "cause" ? read() : text(), configurable:true, writable:true,
        });
      }
      pos++;
      return error;
    }
    function read() {
      const tag = peek();
      take(1);
      switch (tag) {
        case "_": return undefined;
        case "0": return null;
        case "T": case "F": return tag === "T";
        case "U": return uint();
        case "I": { const n = uint(); return (n >>> 1) ^ -(n & 1); }
        case "N": return double();
        case "Z": return bigint();
        case '"': case "c": case "S": {
          const n = uint(), start = take(n);
          if (tag === "c" && (n & 1)) invalid();
          return bytes.toString(tag === '"' ? "latin1" : tag === "c" ? "utf16le" : "utf8", start, pos);
        }
        case "^": {
          const id = uint();
          if (id >= refs.length) invalid();
          return refs[id];
        }
        case "o": return properties(remember({}), "{");
        case "A": case "a": {
          const n = uint(), dense = tag === "A";
          if (dense && n > bytes.length - pos) invalid();
          const list = remember([]);
          if (dense) for (let i = 0; i < n; i++) {
            if (peek() === "-") pos++;
            // @ref LLP 0019.003#63-script-contexts — the context may
            // have installed getter-only indices on Object.prototype.
            else if (!handle && i in list)
              Object.defineProperty(list,i,{value:read(),configurable:true,writable:true,enumerable:true});
            else list[i] = read();
          }
          properties(list, dense ? "$" : "@");
          if (uint() !== n || list.length > n) invalid();
          list.length = n;
          return list;
        }
        case ";": case "'": {
          const map = tag === ";", obj = remember(map ? new Map() : new Set());
          let count = 0;
          while (peek() !== (map ? ":" : ",")) {
            if (map) obj.set(read(), read());
            else obj.add(read());
            count += map ? 2 : 1;
          }
          pos++;
          if (uint() !== count) invalid();
          return obj;
        }
        case "B": case "\\": {
          if (ipc && tag === "\\") {
            const kind = uint();
            if (kind === 1) {
              // The host object and its property snapshot have distinct
              // wire IDs. A later reference to either names the same copy.
              if (peek() !== "o") invalid();
              take(1);
              const snapshot = remember({});
              remember(snapshot);
              return properties(snapshot, "{");
            }
            if (kind !== 0) throw Object.assign(new Error("Invalid IPC host object"), {code:"ERR_INVALID_STATE"});
          }
          const type = tag === "B" ? -1 : uint(), n = uint(), start = take(n);
          const raw = new Uint8Array(n);
          raw.set(bytes.subarray(start,pos));
          if (type === -1) return remember(raw.buffer);
          const View = views[type];
          if (!View || n % (View.BYTES_PER_ELEMENT || 1)) invalid();
          return remember(View === Buffer ? Buffer.from(raw.buffer) : new View(raw.buffer));
        }
        case "D": return remember(new Date(double()));
        case "R": {
          const source = text(), bits = uint();
          if (bits & ~0x1bf) invalid();
          let flags = "";
          for (let i = 0; i < flagBits.length; i++) if (bits & (1 << i)) flags += flagBits[i];
          return remember(new RegExp(source, flags));
        }
        case "r": return readError();
        case "x": case "y": return remember(Object(tag === "y"));
        case "n": return remember(Object(double()));
        case "s": return remember(Object(text()));
        case "z": return remember(Object(bigint()));
        default: invalid();
      }
    }
    if (byte() !== 255 || uint() !== 15) invalid();
    return read();
  }

  function serialize(value) { return encode(value,false); }
  function deserialize(input) { return decode(input,false); }
  if (!handle) return {serialize, deserialize};
  // @ref LLP 0019.003#44-child-processes — IPC adds a host object
  // discriminator. Keep the public serializer and script contexts unchanged.
  handle._ctx.advancedIpc = {
    encode(value) { return encode(value,true); },
    decode(input) { return decode(input,true); },
  };
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — expose the
  // collector's actual regions. They share one allocation budget.
  function getHeapSpaceStatistics() {
    const stats = host.heapStats(true);
    function space(space_name, space_size, space_used_size, physical_space_size = space_used_size) {
      return {space_name,space_size,space_used_size,
        space_available_size:Math.min(space_size-space_used_size,stats.available),physical_space_size};
    }
    return [
      space("template_space",stats.templateSize,stats.template),
      space("new_space",stats.youngSize,stats.young,stats.youngTouched),
      space("old_space",stats.oldSize,stats.old),
    ];
  }
  Object.assign(handle._ctx.modules["node:v8"], {serialize, deserialize, getHeapSpaceStatistics});
}
