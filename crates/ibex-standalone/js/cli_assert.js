// @ref LLP 0019.003#33-assertions — one comparator for node:assert, util and test.
export function init(host, handle) {
  const {Date, URL} = globalThis;
  const { modules, viewType } = handle._ctx;
  const inspect = value => modules["node:util"].inspect(value, { customInspect: false });
  const _abByteLength = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength")?.get;
  const _sabByteLength = typeof SharedArrayBuffer === "function"
    ? Object.getOwnPropertyDescriptor(SharedArrayBuffer.prototype, "byteLength")?.get
    : null;
  const _reSource = Object.getOwnPropertyDescriptor(RegExp.prototype, "source")?.get;
  const _reFlags = Object.getOwnPropertyDescriptor(RegExp.prototype, "flags")?.get;
  const _mapSize = Object.getOwnPropertyDescriptor(Map.prototype, "size")?.get;
  const _setSize = Object.getOwnPropertyDescriptor(Set.prototype, "size")?.get;

  function isArrayBufferInstance(x) {
    if (!_abByteLength) return x instanceof ArrayBuffer;
    try { _abByteLength.call(x); return true; } catch { return false; }
  }

  function isSharedArrayBufferInstance(x) {
    if (!_sabByteLength) return false;
    try { _sabByteLength.call(x); return true; } catch { return false; }
  }

  function isRegExpInstance(x) {
    if (!_reSource || !_reFlags) return x instanceof RegExp;
    try { _reSource.call(x); _reFlags.call(x); return true; } catch { return false; }
  }

  // @ref LLP 0019.003#63-script-contexts — the local proxy target has
  // neither the original prototype nor the collection's internal slots.
  const reference = value => handle._ctx.contextReference?.(value);
  const collectionKind = value => reference(value)?.collection ?? host.collectionKind(value);
  function prototype(value) {
    const ref = reference(value);
    return ref ? ref.prototype() : Object.getPrototypeOf(value);
  }
  const contents = value => reference(value)?.snapshot() ?? value;
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — value_kind in
  // proc_ops.rs also supplies the tag for references from script contexts.
  const {valueKind} = host;
  function nativeKind(value) {
    const kind = valueKind(value);
    return kind === -1 ? reference(value)?.valueKind ?? kind : kind;
  }
  const isPromise = value => nativeKind(value) === -2;

  function isArrayIndexKey(k, len) {
    if (typeof k !== "string" || k.length === 0) return false;
    const n = Number(k);
    return Number.isInteger(n) && n >= 0 && n < len && String(n) === k;
  }

  const loose = 0, strict = 1, partial = 2;
  const tag = x => Object.prototype.toString.call(x);
  const enumerable = (obj, key) => Object.prototype.propertyIsEnumerable.call(obj, key);
  const object = x => typeof x === "object" && x !== null;
  const equivalent = (a,b) => a == b || (Number.isNaN(a) && Number.isNaN(b));

  function ownKeys(obj, mode, indexed, error) {
    // Built-in objects store additional properties separately from their
    // elements. Object.keys alone can miss these fields in the VM.
    let keys;
    if (Array.isArray(obj)) keys = Object.keys(obj);
    else {
      const names = indexed && host.viewNames ? host.viewNames(obj) : Object.getOwnPropertyNames(obj);
      keys = names.filter(k => enumerable(obj,k));
    }
    if (mode !== loose) {
      for (const sym of Object.getOwnPropertySymbols(obj)) if (enumerable(obj,sym)) keys.push(sym);
    }
    if (indexed) return keys.filter(k => !isArrayIndexKey(k,obj.length));
    // @ref LLP 0019.003#44-child-processes — errors can cross call sites.
    if (error) return keys.filter(k => k !== "stack" && k !== "cause" && k !== "errors" &&
      k !== "name" && k !== "message");
    return keys;
  }

  function properties(a, b, state, indexed, error) {
    const keys = ownKeys(b,state.mode,indexed,error);
    if (state.mode !== partial && ownKeys(a,state.mode,indexed,error).length !== keys.length) return false;
    for (const k of keys) if (!enumerable(a,k)) return false;
    for (const k of keys) {
      const left = a[k], right = b[k];
      if (same(left,right,state)) continue;
      // Capture the values we already read. Re-reading a getter to explain
      // a failure can change the result or throw a different exception.
      if (state.detail) {
        const fields = state.detail.fields ??= new WeakMap();
        fields.set(a,[k,left]);
        fields.set(b,[k,right]);
      }
      return false;
    }
    return true;
  }

  function bytes(a,b,mode) {
    if (a.length < b.length || (mode !== partial && a.length !== b.length)) return false;
    let i = 0;
    for (let j = 0; j < b.length; j++) {
      if (mode === partial) while (i < a.length && a[i] !== b[j]) i++;
      if (i === a.length || a[i++] !== b[j]) return false;
    }
    return true;
  }

  function arrays(a,b,state) {
    if (state.mode !== partial) return a.length === b.length && properties(a,b,state,false,false);
    if (a.length < b.length) return false;
    // Visit populated indices in order. A hole is not an undefined element.
    const actual = Object.keys(a);
    let i = 0;
    for (const key of Object.keys(b)) {
      if (!isArrayIndexKey(key,b.length)) continue;
      const value = b[key];
      for (;;) {
        if (i === actual.length || !isArrayIndexKey(actual[i],a.length)) return false;
        if (same(a[actual[i++]],value,state)) break;
      }
    }
    return properties(a,b,state,true,false);
  }

  function collection(a,b,state,map) {
    const proto = map ? Map.prototype : Set.prototype;
    const size = map ? _mapSize : _setSize;
    const total = size.call(a), required = size.call(b);
    if (total < required || (state.mode !== partial && total !== required)) return false;
    const pending = [];
    const used = new Set();
    // Primitive keys in strict comparisons have a unique candidate. Avoid
    // quadratic scans of large sets and maps in this common case.
    for (const key of proto.keys.call(b)) {
      const value = map ? proto.get.call(b,key) : undefined;
      if (!object(key) && proto.has.call(a,key) && (!map || same(proto.get.call(a,key),value,state))) {
        used.add(key);
      } else if (!object(key) && state.mode !== loose) {
        return false;
      } else {
        pending.push([key,value]);
      }
    }
    for (const [key,value] of pending) {
      let found = false;
      for (const candidate of proto.keys.call(a)) {
        if (used.has(candidate) || !same(candidate,key,state)) continue;
        if (map && !same(proto.get.call(a,candidate),value,state)) continue;
        used.add(candidate);
        found = true;
        break;
      }
      if (!found) return false;
    }
    return true;
  }

  function errors(a,b,state) {
    if (a.name !== b.name || ((state.mode !== partial || b.message) && a.message !== b.message)) return false;
    for (const key of ["cause","errors"]) {
      if (state.mode === partial && !Object.hasOwn(b,key)) continue;
      if (Object.hasOwn(a,key) !== Object.hasOwn(b,key)) return false;
      if (Object.hasOwn(b,key) && !same(a[key],b[key],state)) return false;
    }
    return properties(a,b,state,false,true);
  }

  function unbox(value,brand) {
    switch (brand) {
      case "[object Number]": return Number.prototype.valueOf.call(value);
      case "[object Boolean]": return Boolean.prototype.valueOf.call(value);
      case "[object String]": return String.prototype.valueOf.call(value);
      case "[object Symbol]": return Symbol.prototype.valueOf.call(value);
      case "[object BigInt]": return BigInt.prototype.valueOf.call(value);
      case "[object Date]": return Date.prototype.getTime.call(value);
    }
  }

  function objects(a,b,state) {
    const brand = tag(a);
    if (brand !== tag(b)) return false;
    if (Array.isArray(a) || Array.isArray(b)) {
      return Array.isArray(a) && Array.isArray(b) && arrays(a,b,state);
    }
    if (ArrayBuffer.isView(a) || ArrayBuffer.isView(b)) {
      if (!ArrayBuffer.isView(a) || !ArrayBuffer.isView(b)) return false;
      const kind = viewType.call(a);
      if (kind !== viewType.call(b)) return false;
      if (state.mode === loose && (kind === "Float16Array" || kind === "Float32Array" || kind === "Float64Array")) {
        if (!bytes(a,b,loose)) return false;
      } else if (!bytes(new Uint8Array(a.buffer,a.byteOffset,a.byteLength),
                        new Uint8Array(b.buffer,b.byteOffset,b.byteLength),state.mode)) return false;
      return properties(a,b,state,kind !== undefined,false);
    }
    const aError = host.isNativeError(a) || a instanceof Error;
    const bError = host.isNativeError(b) || b instanceof Error;
    if (aError || bError) return aError && bError && errors(a,b,state);
    const kind = collectionKind(a);
    if (kind !== collectionKind(b) || kind === 7 || kind === 8 || isPromise(a) || isPromise(b)) return false;
    if (kind === 1 || kind === 2) {
      return collection(contents(a),contents(b),state,kind === 1) && properties(a,b,state,false,false);
    }
    // A user-supplied toStringTag alone is not evidence of internal slots.
    if (brand === "[object Object]" && !(Symbol.toStringTag in a) && !(Symbol.toStringTag in b))
      return properties(a,b,state,false,false);
    if (isRegExpInstance(a) || isRegExpInstance(b)) {
      if (!isRegExpInstance(a) || !isRegExpInstance(b) || _reSource.call(a) !== _reSource.call(b) ||
          _reFlags.call(a) !== _reFlags.call(b) || a.lastIndex !== b.lastIndex) return false;
    } else if (isArrayBufferInstance(a) || isSharedArrayBufferInstance(a)) {
      if (isArrayBufferInstance(a) !== isArrayBufferInstance(b) ||
          isSharedArrayBufferInstance(a) !== isSharedArrayBufferInstance(b) ||
          !bytes(new Uint8Array(a),new Uint8Array(b),state.mode)) return false;
    } else if (isArrayBufferInstance(b) || isSharedArrayBufferInstance(b)) return false;
    else if (typeof URL === "function" && (a instanceof URL || b instanceof URL)) {
      if (!(a instanceof URL) || !(b instanceof URL) || a.href !== b.href) return false;
    } else {
      let x, y;
      try { x = unbox(a,brand); } catch { x = noSlot; }
      try { y = unbox(b,brand); } catch { y = noSlot; }
      if (!Object.is(x,y)) return false;
    }
    return properties(a,b,state,false,false);
  }
  const noSlot = Symbol();

  function same(a,b,state) {
    if (Object.is(a,b)) return true;
    if (!object(a) || !object(b)) return state.mode === loose && !object(a) && !object(b) && equivalent(a,b);
    if (state.mode === strict && !state.skipPrototype && prototype(a) !== prototype(b))
      return false;
    // Only active pairs constrain cycles. Shared references in independent
    // branches, and failed unordered candidates, must not affect each other.
    if (state.left.has(a) || state.right.has(b)) return state.left.get(a) === b && state.right.get(b) === a;
    state.left.set(a,b);
    state.right.set(b,a);
    const result = objects(a,b,state);
    state.left.delete(a);
    state.right.delete(b);
    return result;
  }
  function compare(a,b,mode,skipPrototype,detail) {
    return same(a,b,{mode,skipPrototype,detail,left:new Map(),right:new Map()});
  }
  function isDeepStrictEqual(a,b,skipPrototype = false) {
    return compare(a,b,strict,skipPrototype);
  }

  function invalid(code, message) {
    return Object.assign(new TypeError(message), { code });
  }
  function received(value) {
    if (value == null) return String(value);
    if (object(value)) return value.constructor?.name ? "an instance of " + value.constructor.name : inspect(value);
    if (typeof value === "function") return "function " + value.name;
    return "type " + typeof value + " (" + inspect(value) + ")";
  }
  function argument(name, type, value) {
    return invalid("ERR_INVALID_ARG_TYPE",'The "' + name + '" argument must be ' + type + ". Received " + received(value));
  }

  function finish(value,seen,text) {
    const ref = seen.get(value);
    seen.delete(value);
    return ref ? "<ref *"+ref+"> "+text : text;
  }
  // Report data fields and observed getter results without invoking
  // application getters again or running a custom inspection hook.
  function render(value, seen = new Map(), fields) {
    if (!object(value) || seen.size >= 10) return inspect(value);
    if (seen.has(value)) {
      if (!seen.get(value)) seen.set(value,seen.count=(seen.count ?? 0)+1);
      return "[Circular *"+seen.get(value)+"]";
    }
    const array = Array.isArray(value), error = host.isNativeError(value);
    const view = ArrayBuffer.isView(value) && !(value instanceof DataView);
    let start = "{", end = "}", keys;
    if (error) {
      start = "[" + Error.prototype.toString.call(value) + "]";
      keys = ownKeys(value,strict,false,true);
      for (const k of ["cause","errors"]) if (Object.hasOwn(value,k)) keys.push(k);
      if (!keys.length) return start;
      start += " {";
    } else if (array || view) {
      if (value.length > 1000) return inspect(value);
      start = "[";
      if (view) {
        const name = value.constructor?.name;
        start = name + "(" + value.length + ") " + (name === "Buffer" ? "[Uint8Array] " : "") + "[";
      }
      end = "]";
      keys = Object.getOwnPropertyNames(value).filter(k => enumerable(value,k));
    } else if (collectionKind(value) === 1 || collectionKind(value) === 2) {
      const map = collectionKind(value) === 1, data = contents(value);
      const size = (map ? _mapSize : _setSize).call(data);
      if (size === 0 || size > 1000) return inspect(data);
      seen.set(value,0);
      const entries = [];
      if (map) {
        for (const [key,item] of Map.prototype.entries.call(data))
          entries.push(render(key,seen,fields) + " => " + render(item,seen,fields));
      } else {
        for (const item of Set.prototype.values.call(data)) entries.push(render(item,seen,fields));
      }
      return finish(value,seen,(map ? "Map" : "Set") + "(" + size + ") {\n  " +
        entries.sort().join(",\n").replace(/\n/g,"\n  ") + "\n}");
    } else if (typeof URL === "function" && value instanceof URL) {
      return "URL { href: " + inspect(value.href) + " }";
    } else if (value instanceof Date || value instanceof RegExp) {
      const name = value.constructor?.name;
      const label = name === "Date" || name === "RegExp" ? "" : name + " ";
      let desc = label + inspect(value);
      if (value instanceof Date) {
        try {
          if (Number.isFinite(Date.prototype.getTime.call(value))) desc = label + Date.prototype.toISOString.call(value);
        } catch { return desc; }
      }
      keys = Object.getOwnPropertyNames(value).filter(k => enumerable(value,k));
      if (!keys.length && !Object.getOwnPropertySymbols(value).some(k => enumerable(value,k))) return desc;
      start = desc + " {";
    } else {
      const args = nativeKind(value) === -9;
      if (!args && tag(value) !== "[object Object]") return inspect(value);
      const proto = Object.getPrototypeOf(value);
      if (args) start = "[Arguments] {";
      else if (proto === null) start = "[Object: null prototype] {";
      else if (proto !== Object.prototype && proto.constructor?.name) start = proto.constructor.name + " {";
      keys = Object.keys(value);
    }
    if (!error) for (const key of Object.getOwnPropertySymbols(value)) if (enumerable(value,key)) keys.push(key);
    if (host.isProxy(value)) { start = "Proxy(" + start; end += ")"; }
    if (!keys.length) return start + end;
    if (!array && !view) keys.sort((a,b) => String(a) < String(b) ? -1 : String(a) > String(b) ? 1 : 0);
    seen.set(value,0);
    const observed = fields?.get(value);
    const parts = [];
    for (const k of keys) {
      const desc = Object.getOwnPropertyDescriptor(value,k);
      if (!desc) continue;
      let label = "";
      if (typeof k === "symbol") label = String(k) + ": ";
      else if (!desc.enumerable) label = "[" + k + "]: ";
      else if (!(array || view) || !isArrayIndexKey(k,value.length))
        label = (/^[a-zA-Z_$][a-zA-Z0-9_$]*$/.test(k) ? k : inspect(k)) + ": ";
      let text;
      if (Object.hasOwn(desc,"value")) text = render(desc.value,seen,fields);
      else if (!desc.get) text = "[Setter]";
      else {
        const name = desc.set ? "Getter/Setter" : "Getter";
        text = "[" + name + (observed?.[0] === k ? ": " + render(observed[1],seen,fields) : "") + "]";
      }
      parts.push(label + text.replace(/\n/g,"\n  "));
    }
    return finish(value,seen,start + "\n  " + parts.join(",\n  ") + "\n" + end);
  }

  function difference(left,right,full) {
    const a = left.split("\n"), b = right.split("\n");
    // Ignore commas when an insertion makes a former last item non-final.
    const x = a.map(line => line.replace(/,$/,"")), y = b.map(line => line.replace(/,$/,""));
    const lines = [];
    const common = (i,j) => lines.push("  " + (a[i].length >= b[j].length ? a[i] : b[j]));
    let i = 0, j = 0, n = a.length, m = b.length;
    while (i < n && j < m && x[i] === y[j]) common(i++,j++);
    // For small edits align repeated lines from the front. Removing a
    // matching suffix early can hide an insertion at the end of a run.
    if ((n-i)*(m-j) > 16384) {
      while (n > i && m > j && x[n-1] === y[m-1]) { n--; m--; }
    }
    // Align shared lines within small edits. Bound the table even for
    // enormous assertions and fall back to replacing the changed span.
    if (n > i && m > j && (n-i)*(m-j) <= 16384) {
      const width = m-j+1;
      const lcs = new Uint16Array((n-i+1)*width);
      for (let r = n-1; r >= i; r--) {
        for (let c = m-1; c >= j; c--) {
          const k = (r-i)*width+c-j;
          lcs[k] = x[r] === y[c] ? 1 + lcs[k+width+1] : Math.max(lcs[k+width],lcs[k+1]);
        }
      }
      let k = 0;
      while (i < n && j < m) {
        if (x[i] === y[j]) { common(i++,j++); k += width+1; }
        else if (lcs[k+width] >= lcs[k+1]) { lines.push("+ " + a[i++]); k += width; }
        else { lines.push("- " + b[j++]); k++; }
      }
    }
    while (i < n) lines.push("+ " + a[i++]);
    while (j < m) lines.push("- " + b[j++]);
    while (i < a.length) common(i++,j++);
    let header = "+ actual - expected\n";
    if (!full) {
      let write = 0, run = 0, skipped = false;
      for (const line of lines) {
        if (line[0] === " ") {
          run++;
        } else {
          if (run >= 8) {
            const last = lines[write-1];
            write -= run-5;
            lines[write++] = "...";
            lines[write++] = last;
            skipped = true;
          }
          run = 0;
        }
        lines[write++] = line;
      }
      lines.length = write - Math.max(0,run-5);
      if (skipped) header += "... Skipped lines\n";
    }
    return header + "\n" + lines.join("\n") + "\n";
  }

  function assertionMessage(actual,expected,op,message,full,fields) {
    const strictComparison = op === "strictEqual" || op === "deepStrictEqual" || op === "partialDeepStrictEqual";
    if (!strictComparison && message != null) return String(message);
    if (op === "deepEqual" || op === "notDeepEqual") {
      const options = {compact:false,depth:1000,customInspect:false,maxArrayLength:Infinity,sorted:true};
      const limit = (text,n) => !full && text.length > n ? text.slice(0,n-3) + "..." : text;
      const left = modules["node:util"].inspect(actual,options);
      const right = modules["node:util"].inspect(expected,options);
      if (op === "notDeepEqual" && left === right)
        return limit('Expected "actual" not to be loosely deep-equal to:\n\n' + left,1024);
      const negative = op === "notDeepEqual" ? "not " : "";
      return "Expected values " + negative + "to be loosely deep-equal:\n\n" + limit(left,512) +
        "\n\nshould " + negative + "loosely deep-equal\n\n" + limit(right,512);
    }
    const reference = (object(actual) || typeof actual === "function") &&
      (object(expected) || typeof expected === "function");
    const left = render(actual,new Map(),fields);
    if (strictComparison) {
      const right = render(expected,new Map(),fields);
      if (left === right) {
        const lines = left.split("\n");
        if (!full && lines.length > 50) lines.splice(49,lines.length-49,"...");
        return (message || "Values have same structure but are not reference-equal:") +
          "\n\n" + lines.join("\n") + "\n";
      }
      const label = message || (op === "deepStrictEqual" ? "Expected values to be strictly deep-equal:" :
        op === "partialDeepStrictEqual" ? "Expected values to be partially and strictly deep-equal:" :
        reference ? 'Expected "actual" to be reference-equal to "expected":' : "Expected values to be strictly equal:");
      let pointer = "";
      if (!reference && !left.includes("\n") && !right.includes("\n")) {
        const width = left.length + right.length;
        const quotes = (typeof actual === "string" ? 2 : 0) + (typeof expected === "string" ? 2 : 0);
        if (width - quotes <= 12 && !(actual === 0 && expected === 0))
          return label + "\n\n" + left + " !== " + right + "\n";
        if (width <= 80) {
          let i = 0;
          while (i < left.length && left[i] === right[i]) i++;
          if (i >= 3 && i < Math.min(left.length,right.length)) pointer = " ".repeat(i+2) + "^\n";
        }
      }
      return label + "\n" + difference(left,right,full) + pointer;
    }
    if (op === "notDeepStrictEqual" || op === "notStrictEqual") {
      const label = op === "notDeepStrictEqual" ? 'Expected "actual" not to be strictly deep-equal to:' :
        reference ? 'Expected "actual" not to be reference-equal to "expected":' :
        'Expected "actual" to be strictly unequal to:';
      if (!left.includes("\n")) return label + (left.length > 5 ? "\n\n" : " ") + left;
      const lines = left.split("\n");
      if (!full && lines.length > 47) lines.splice(46,lines.length-46,"...");
      return label + "\n\n" + lines.join("\n") + "\n";
    }
    return left + " " + op + " " + render(expected);
  }
  class AssertionError extends Error {
    constructor(options,fields = undefined) {
      if (!object(options)) throw argument("options","of type object",options);
      const { actual, expected, operator, message, diff = "simple" } = options;
      super(assertionMessage(actual,expected,operator,message,diff === "full",fields));
      Object.defineProperty(this,"name",{value:"AssertionError",writable:true,configurable:true});
      this.generatedMessage = !message;
      this.code = "ERR_ASSERTION";
      this.actual = actual;
      this.expected = expected;
      this.operator = operator;
      this.diff = diff;
      const skip = options.stackStartFn ?? options.stackStartFunction;
      if (typeof skip === "function") Error.captureStackTrace?.(this,skip);
    }
    [Symbol.for("nodejs.util.inspect.custom")](depth,options,inspect) {
      // A reporter may still need the original values after inspection.
      const fields = {};
      for (const key of Object.keys(this)) {
        const desc = Object.getOwnPropertyDescriptor(this,key);
        if ((key === "actual" || key === "expected") && typeof desc.value === "string") {
          const lines = desc.value.split("\n",11);
          if (lines.length > 10) desc.value = lines.slice(0,10).join("\n")+"\n...";
          // Node v26 displays the tail after the first 512 code units.
          else if (desc.value.length > 512) desc.value = desc.value.slice(512)+"...";
        }
        Object.defineProperty(fields,key,desc);
      }
      const body = inspect(fields,{...options,customInspect:false,depth:0,compact:false});
      const message = Object.getOwnPropertyDescriptor(this,"message")?.value;
      const stack = Object.getOwnPropertyDescriptor(this,"stack");
      const cached = stack?.value ?? handle._ctx.formattedStacks?.get(stack?.get);
      const title = typeof cached === "string" ? cached :
        "AssertionError [ERR_ASSERTION]: " + (typeof message === "string" ? message : "");
      // Reserve room for both operands inside the inspection byte budget.
      const available = Math.max(0,32768-body.length-4);
      return (title.length > available ? title.slice(0,available)+"..." : title) + " " + body;
    }
    toString() { return this.name + " [" + this.code + "]: " + this.message; }
  }

  const settings = new WeakMap();
  function failure(actual,expected,operator,message,receiver,generated,fields) {
    if (message instanceof Error) throw message;
    const error = new AssertionError({actual,expected,operator,message,diff:settings.get(receiver)?.diff},fields);
    if (generated !== undefined) error.generatedMessage = generated;
    throw error;
  }
  function messageFor(actual,expected,message,args) {
    if (typeof message === "string")
      return args.length ? modules["node:util"].format(message,...args) : message;
    const factory = typeof message === "function";
    if (!factory && !(message instanceof Error) && !host.isNativeError(message))
      throw argument("message","one of type string or function",message);
    if (args.length) {
      const detail = factory ? 'function "' + (message.name || "anonymous") + '"' :
        'error object "' + Error.prototype.toString.call(message) + '"';
      throw invalid("ERR_AMBIGUOUS_ARGUMENT",'The "message" argument is ambiguous. The error message with ' +
        detail + " has trailing arguments that would be ignored.");
    }
    if (!factory) throw message;
    // A faulty diagnostic must not replace the original assertion.
    try {
      const result = message(actual,expected);
      if (typeof result === "string") return result;
    } catch {}
  }
  function ok(value, message, ...args) {
    if (value) return;
    if (!arguments.length) failure(undefined,true,"==","No value argument passed to `assert.ok()`",this,true);
    if (message == null && !args.length) {
      // @ref LLP 0019.003#33-assertions — look through assert(), strict()
      // and the test runner's plan-counting wrapper on the failure path.
      // Skip this one frame by position. A spread call through assert()
      // can enter ok before its closure appears in the GC root snapshot.
      const call = handle._ctx.assertionSites?.().find(site => site.expression);
      if (call) failure(value,true,"==","The expression evaluated to a falsy value:\n\n  " +
        call.expression.replace(/[\x00-\x1f]/g,c => "\\u"+c.charCodeAt(0).toString(16).padStart(4,"0")) +
        "\n",this,true);
    }
    const text = message == null ? undefined : messageFor(value,true,message,args);
    failure(value,true,"==",text,this,message == null);
  }
  function fail(message) {
    failure(undefined,undefined,"fail",message === undefined ? "Failed" : message,this,!message);
  }
  function ifError(value) {
    if (value == null) return;
    let text = value.message;
    if (text === "" && value.constructor) text = value.constructor.name;
    if (typeof text !== "string") text = inspect(value);
    failure(value,null,"ifError","ifError got unwanted exception: " + text,this);
  }

  const methods = { fail, ok, ifError };
  for (const [name,op,positive,mode] of [
    ["equal","==",true],["notEqual","!=",false],
    ["strictEqual","strictEqual",true],["notStrictEqual","notStrictEqual",false],
    ["deepEqual","deepEqual",true,loose],["notDeepEqual","notDeepEqual",false,loose],
    ["deepStrictEqual","deepStrictEqual",true,strict],["notDeepStrictEqual","notDeepStrictEqual",false,strict],
    ["partialDeepStrictEqual","partialDeepStrictEqual",true,partial]
  ]) {
    methods[name] = function (a,b,message,...args) {
      if (arguments.length < 2) throw invalid("ERR_MISSING_ARGS",
        'The "actual" and "expected" arguments must be specified');
      const detail = positive && (mode === strict || mode === partial) ? {} : undefined;
      const matches = mode === undefined ? (op === "==" || op === "!=" ? equivalent(a,b) : Object.is(a,b))
        : compare(a,b,mode,settings.get(this)?.skipPrototype,detail);
      if (matches !== positive)
        failure(a,b,op,arguments.length > 2 ? messageFor(a,b,message,args) : undefined,this,undefined,detail?.fields);
    };
  }
  const exec = RegExp.prototype.exec;
  function matches(pattern,value) {
    return Reflect.apply(exec,pattern,[value]) !== null;
  }
  function mismatch(value,pattern,positive) {
    if (typeof value !== "string")
      return 'The "string" argument must be of type string. Received type ' + typeof value + " (" + inspect(value) + ")";
    return "The input " + (positive ? "did not match" : "was expected to not match") +
      " the regular expression " + inspect(pattern) + ". Input:\n\n" + inspect(value) + "\n";
  }
  for (const op of ["match","doesNotMatch"]) {
    methods[op] = function (value,pattern,message,...args) {
      if (!isRegExpInstance(pattern)) throw argument("regexp","an instance of RegExp",pattern);
      if (typeof value === "string" && matches(pattern,value) === (op === "match")) return;
      const text = messageFor(value,pattern,message || mismatch(value,pattern,op === "match"),args);
      failure(value,pattern,op,text,this,arguments.length === 2);
    };
  }

  const noError = Symbol();
  const errorClass = expected => Object.prototype.isPrototypeOf.call(Error,expected);
  function instance(actual,expected) {
    return expected.prototype !== undefined && actual instanceof expected;
  }

  function wrongClass(actual,expected) {
    let text = 'The error is expected to be an instance of "' + expected.name + '". Received ';
    if (!host.isNativeError(actual) && !(actual instanceof Error))
      return text + '"' + modules["node:util"].inspect(actual,{depth:-1,customInspect:false}) + '"';
    const name = actual.constructor?.name || actual.name;
    text += name === expected.name ? "an error with identical name but a different prototype." : '"' + name + '"';
    return text + (actual.message ? "\n\nError message:\n\n" + actual.message : "");
  }

  // @ref LLP 0019.003#33-assertions — show only the fields selected by
  // the caller. Keep the thrown value and pattern intact for test reporters.
  class Comparison {}
  function compareError(actual,expected,operator,message,receiver) {
    let left = actual, right = expected;
    if (object(actual)) {
      const keys = new Set(Object.keys(expected));
      if (expected instanceof Error) { keys.add("name"); keys.add("message"); }
      if (!keys.size) throw invalid("ERR_INVALID_ARG_VALUE","The argument 'error' may not be an empty object. Received {}");
      left = new Comparison();
      right = new Comparison();
      let ok = true;
      for (const key of keys) {
        const has = key in actual;
        const received = has ? actual[key] : undefined;
        const pattern = expected[key];
        const match = typeof received === "string" && isRegExpInstance(pattern) && matches(pattern,received);
        if (!has || (!match && !isDeepStrictEqual(received,pattern,settings.get(receiver)?.skipPrototype))) {
          if (message) failure(actual,expected,operator,messageFor(actual,expected,message,[]),receiver);
          ok = false;
        }
        if (has) Object.defineProperty(left,key,{value:received,enumerable:true});
        Object.defineProperty(right,key,{value:match ? received : pattern,enumerable:true});
      }
      if (ok) return;
    }
    const err = new AssertionError({actual:left,expected:right,operator:"deepStrictEqual",
      message,diff:settings.get(receiver)?.diff});
    err.actual = actual;
    err.expected = expected;
    err.operator = operator;
    throw err;
  }

  function expectError(actual,expected,operator,message,receiver,argc) {
    const kind = operator === "throws" ? "exception" : "rejection";
    if (typeof expected === "string" && argc !== 3) {
      if (actual === expected || actual?.message === expected)
        throw invalid("ERR_AMBIGUOUS_ARGUMENT",'The "error/message" argument is ambiguous. The error ' +
          (actual === expected ? "" : "message ") + '"' + expected + '" is identical to the message.');
      message = expected;
      expected = undefined;
    } else if (expected != null && !object(expected) && typeof expected !== "function") {
      throw argument("error","of type function or an instance of Error, RegExp, or Object",expected);
    }
    if (actual === noError) {
      const name = expected?.name ? " (" + expected.name + ")" : "";
      failure(undefined,expected,operator,"Missing expected " + kind + name + (message ? ": " + message : "."),receiver);
    }
    if (expected == null) return;
    const generated = !message;
    if (isRegExpInstance(expected)) {
      const input = String(actual);
      if (matches(expected,input)) return;
      if (generated) message = mismatch(input,expected,true);
    } else if (typeof expected === "function") {
      if (instance(actual,expected)) return;
      if (errorClass(expected)) {
        if (generated) message = wrongClass(actual,expected);
      } else {
        const result = Reflect.apply(expected,{},[actual]);
        if (result === true) return;
        if (generated) message = "The " + (expected.name ? '"' + expected.name + '" ' : "") +
          'validation function is expected to return "true". Received ' + inspect(result) +
          (actual instanceof Error ? "\n\nCaught error:\n\n" + actual : "");
      }
    } else {
      return compareError(actual,expected,operator,message,receiver);
    }
    failure(actual,expected,operator,message,receiver,generated);
  }
  function unwanted(actual,expected,operator,message,receiver) {
    if (actual === noError) return;
    if (typeof expected === "string") { message = expected; expected = undefined; }
    if (isRegExpInstance(expected)) {
      if (!matches(expected,String(actual))) throw actual;
    } else if (typeof expected === "function") {
      if (!instance(actual,expected) &&
          (errorClass(expected) || Reflect.apply(expected,{},[actual]) !== true)) throw actual;
    } else if (expected) {
      throw argument("expected","of type function or an instance of RegExp",expected);
    }
    const type = operator === "doesNotThrow" ? "exception" : "rejection";
    failure(actual,expected,operator,"Got unwanted " + type + (message ? ": " + message : ".") +
      '\nActual message: "' + actual?.message + '"',receiver);
  }
  function thrown(fn) {
    if (typeof fn !== "function") throw argument("fn","of type function",fn);
    try { fn(); } catch (error) { return error; }
    return noError;
  }
  function rejection(fn) {
    const promise = typeof fn === "function" ? fn() : fn;
    if (!object(promise) || typeof promise.then !== "function" || typeof promise.catch !== "function") {
      if (typeof fn !== "function") throw argument("promiseFn","of type function or an instance of Promise",fn);
      throw invalid("ERR_INVALID_RETURN_VALUE",'Expected instance of Promise to be returned from the "promiseFn" function but got ' +
        received(promise) + ".");
    }
    return Promise.resolve(promise).then(() => noError,error => ({error}));
  }
  methods.throws = function (fn,expected,message) {
    expectError(thrown(fn),expected,"throws",message,this,arguments.length);
  };
  methods.doesNotThrow = function (fn,expected,message) {
    unwanted(thrown(fn),expected,"doesNotThrow",message,this);
  };
  methods.rejects = async function rejects(fn,expected,message) {
    const result = await rejection(fn);
    expectError(result === noError ? noError : result.error,expected,"rejects",message,this,arguments.length);
  };
  methods.doesNotReject = async function doesNotReject(fn,expected,message) {
    const result = await rejection(fn);
    unwanted(result === noError ? noError : result.error,expected,"doesNotReject",message,this);
  };

  const aliases = {
    equal: methods.strictEqual, notEqual: methods.notStrictEqual,
    deepEqual: methods.deepStrictEqual, notDeepEqual: methods.notDeepStrictEqual,
  };
  function Assert(options) {
    if (!new.target) throw invalid("ERR_CONSTRUCT_CALL_REQUIRED","Cannot call Assert without new");
    const { diff = "simple", strict = true, skipPrototype = false } = options ?? {};
    if (diff !== "simple" && diff !== "full") throw invalid("ERR_INVALID_ARG_VALUE",
      "The property 'options.diff' must be one of: 'simple', 'full'. Received " + inspect(diff));
    settings.set(this,{diff,skipPrototype});
    this.AssertionError = AssertionError;
    if (strict) Object.assign(this,aliases);
  }
  Object.assign(Assert.prototype,methods);
  function assert(...args) { return ok(...args); }
  function strictAssert(...args) { return ok(...args); }
  Object.assign(assert,{AssertionError},methods,{strict:strictAssert,Assert});
  Object.assign(strictAssert,assert,aliases);
  modules["node:assert"] = assert;
  modules["node:assert/strict"] = strictAssert;
  const types = {
    isPromise,
    isAsyncFunction(value) { const k = nativeKind(value); return k === -5 || k === -7; },
    isGeneratorFunction(value) { const k = nativeKind(value); return k === -6 || k === -7; },
    isGeneratorObject: value => nativeKind(value) === -8,
    isArgumentsObject: value => nativeKind(value) === -9,
    // Dates, regexps and boxed primitives cross contexts as native copies.
    isRegExp: value => valueKind(value) === -10,
    isBooleanObject: value => valueKind(value) === -11,
    isNumberObject: value => valueKind(value) === -12,
    isStringObject: value => valueKind(value) === -13,
    isSymbolObject: value => valueKind(value) === -14,
    isBigIntObject: value => valueKind(value) === -15,
    isBoxedPrimitive(value) { const k = valueKind(value); return k <= -11 && k >= -15; },
    isDate: value => valueKind(value) === -16,
    isExternal: value => host.isExternal(value),
    isArrayBuffer: isArrayBufferInstance,
    isSharedArrayBuffer: isSharedArrayBufferInstance,
    isAnyArrayBuffer: value => isArrayBufferInstance(value) || isSharedArrayBufferInstance(value),
    isArrayBufferView: ArrayBuffer.isView,
    isTypedArray: value => viewType.call(value) !== undefined,
    isDataView: value => ArrayBuffer.isView(value) && viewType.call(value) === undefined,
  };
  // @ref LLP 0019.003#33-assertions — util.diff exposes individual edits.
  // Index strings as UTF-16. Array elements are already whole tokens.
  function diff(actual,expected) {
    if (actual === expected) return [];
    for (const [name,value] of [["actual",actual],["expected",expected]]) {
      if (typeof value === "string") continue;
      if (!Array.isArray(value)) throw handle._ctx.argumentTypeError(name,"string",value);
      for (let i = 0; i < value.length; i++)
        if (typeof value[i] !== "string")
          throw handle._ctx.argumentTypeError(name+"["+i+"]","string",value[i]);
    }
    const n = actual.length, m = expected.length, edits = [];
    // Myers frontier. Row d stores the furthest actual index after d edits,
    // indexed by the count of deletions. Prefer a deletion on equal paths.
    const rows = [];
    function inserted(row,i) {
      return i === 0 || (i < row.length && row[i-1] < row[i]);
    }
    function finish(x,y) {
      for (let d = rows.length; d > 0; d--) {
        const row = rows[d-1], i = (x-y+d)/2;
        const add = inserted(row,i);
        const end = add ? row[i] : row[i-1]+1;
        while (x > end) { edits.push([0,actual[--x]]); y--; }
        edits.push(add ? [-1,expected[--y]] : [1,actual[--x]]);
      }
      while (x) edits.push([0,actual[--x]]);
      return edits.reverse();
    }
    // Limit the trace to about 2 MiB even for wholly different inputs.
    for (let d = 0; d <= Math.min(1024,n+m); d++) {
      const row = new Int32Array(d+1), previous = rows[d-1];
      for (let i = Math.max(0,d-m); i <= Math.min(d,n); i++) {
        let x = !d ? 0 : inserted(previous,i) ? previous[i] : previous[i-1]+1;
        let y = x-2*i+d;
        while (x < n && y < m && actual[x] === expected[y]) { x++; y++; }
        if (x === n && y === m) return finish(x,y);
        row[i] = x;
      }
      rows.push(row);
    }
    // As in assertion formatting, retain the common ends on large replacements.
    let start = rows[0][0], end = 0;
    for (let i = 0; i < start; i++) edits.push([0,actual[i]]);
    while (end < Math.min(n,m)-start && actual[n-end-1] === expected[m-end-1]) end++;
    for (let i = start; i < n-end; i++) edits.push([1,actual[i]]);
    for (let i = start; i < m-end; i++) edits.push([-1,expected[i]]);
    for (let i = n-end; i < n; i++) edits.push([0,actual[i]]);
    return edits;
  }
  return { isDeepStrictEqual, collectionKind, types, diff };
}
