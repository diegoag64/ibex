// Pure-JS Tier 1 Node utility modules: util, assert, readline, querystring, perf_hooks,
// stream/web, stream/promises, string_decoder, tty, console, module (`LLP 0019`).

export function init(host, handle, listenerAccess) {
  const { Buffer, EventEmitter, proc, normEnc, modules, pathDirname, pathResolve, fileURLToPath, readFileSync } = handle._ctx;

  // Annex B codecs operate on individual UTF-16 units. ESLint loads both
  // globals while building its table of known pure functions.
  const legacyCodecs = {
    escape(value) {
      const s = `${value}`;
      let out = "";
      for (let i = 0; i < s.length; i++) {
        const c = s.charCodeAt(i);
        if (c >= 48 && c <= 57 || c >= 65 && c <= 90 || c >= 97 && c <= 122 ||
            "@*_+-./".includes(s[i])) out += s[i];
        else out += (c < 256 ? "%" : "%u") + c.toString(16).toUpperCase().padStart(c < 256 ? 2 : 4, "0");
      }
      return out;
    },
    unescape(value) {
      const s = `${value}`;
      let out = "";
      for (let i = 0; i < s.length; i++) {
        if (s[i] === "%") {
          const wide = s[i + 1] === "u", start = i + (wide ? 2 : 1), width = wide ? 4 : 2;
          const hex = s.slice(start, start + width);
          if (hex.length === width && /^[0-9a-fA-F]+$/.test(hex)) {
            out += String.fromCharCode(parseInt(hex, 16));
            i = start + width - 1;
            continue;
          }
        }
        out += s[i];
      }
      return out;
    },
  };
  for (const name of ["escape", "unescape"]) {
    Object.defineProperty(globalThis, name, { value: legacyCodecs[name], configurable: true, writable: true });
  }

  const eventTypeError = what => Object.assign(new TypeError("Invalid " + what), {code:"ERR_INVALID_ARG_TYPE"});
  if (listenerAccess) {
    EventEmitter.getEventListeners = (emitter, name) => {
      if (typeof emitter?.listeners === "function") return emitter.listeners(name);
      if (emitter instanceof EventTarget) return listenerAccess.list(emitter, name);
      throw eventTypeError("emitter");
    };
    EventEmitter.listenerCount = (emitter, name) => typeof emitter?.listenerCount === "function"
      ? emitter.listenerCount(name) : EventEmitter.getEventListeners(emitter, name).length;
    EventEmitter.addAbortListener = (signal, listener) => {
      if (!(signal instanceof EventTarget) || typeof signal.aborted !== "boolean") throw eventTypeError("signal");
      if (typeof listener !== "function") throw eventTypeError("listener");
      if (signal.aborted) queueMicrotask(listener);
      else listenerAccess.watchAbort(signal, listener);
      return { [Symbol.dispose]() { signal.removeEventListener("abort", listener); } };
    };
  }

  // @ref LLP 0019.003#44-child-processes — a worker pool can forward
  // on/once to a subprocess without forwarding its removal methods.
  EventEmitter.once = function (emitter, name, options = {}) {
    return new Promise((resolve, reject) => {
      if (!options || typeof options !== "object" || Array.isArray(options))
        throw Object.assign(new TypeError('The "options" argument must be of type object'), {code:"ERR_INVALID_ARG_TYPE"});
      const {signal} = options;
      const web = typeof emitter?.on !== "function";
      if (web && typeof emitter?.addEventListener !== "function") throw eventTypeError("emitter");
      if (signal !== undefined && (!(signal instanceof EventTarget) || typeof signal.aborted !== "boolean"))
        throw eventTypeError("options.signal");
      function cleanup() {
        if (web) emitter.removeEventListener(name, onEv);
        else {
          const remove = emitter.removeListener || emitter.off;
          remove?.call(emitter, name, onEv);
          if (name !== "error") remove?.call(emitter, "error", onErr);
        }
        signal?.removeEventListener("abort", abort);
      }
      function onEv(...args) { cleanup(); resolve(args); }
      function onErr(err) { cleanup(); reject(err); }
      function abort() {
        onErr(Object.assign(new Error("The operation was aborted"),
          {name:"AbortError", code:"ABORT_ERR", cause:signal.reason}));
      }
      if (signal?.aborted) return abort();
      if (signal && listenerAccess) listenerAccess.watchAbort(signal, abort);
      else signal?.addEventListener("abort", abort, {once:true});
      if (web) emitter.addEventListener(name, onEv, {once:true});
      else {
        emitter.once(name, onEv);
        if (name !== "error") emitter.once("error", onErr);
      }
    });
  };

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

  function isMapInstance(x) {
    if (!_mapSize) return x instanceof Map;
    try { _mapSize.call(x); return true; } catch { return false; }
  }

  function isSetInstance(x) {
    if (!_setSize) return x instanceof Set;
    try { _setSize.call(x); return true; } catch { return false; }
  }

  function isArrayIndexKey(k, len) {
    if (typeof k !== "string" || k.length === 0) return false;
    const n = Number(k);
    return Number.isInteger(n) && n >= 0 && n < len && String(n) === k;
  }

  function bytesEqual(ua, ub) {
    if (ua.length !== ub.length) return false;
    for (let i = 0; i < ua.length; i++) if (ua[i] !== ub[i]) return false;
    return true;
  }

  function ownEnumerableKeys(obj, skipElements) {
    const keys = [];
    const names = skipElements && host.viewNames ? host.viewNames(obj) : Object.getOwnPropertyNames(obj);
    const error = obj instanceof Error;
    for (let i = 0; i < names.length; i++) {
      if (error && names[i] === "stack") continue;
      if (Object.prototype.propertyIsEnumerable.call(obj, names[i])) keys.push(names[i]);
    }
    const syms = Object.getOwnPropertySymbols(obj);
    for (let i = 0; i < syms.length; i++) {
      if (Object.prototype.propertyIsEnumerable.call(obj, syms[i])) keys.push(syms[i]);
    }
    return keys;
  }

  // --- Deep strict equality (replaces JSON.stringify hack) ---
  function isDeepStrictEqual(a, b, seen) {
    if (Object.is(a, b)) return true;
    if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
    if (Object.getPrototypeOf(a) !== Object.getPrototypeOf(b)) return false;

    const aIsDate = a instanceof Date;
    const bIsDate = b instanceof Date;
    if (aIsDate || bIsDate) {
      if (!aIsDate || !bIsDate) return false;
      let ta, tb;
      try { ta = Date.prototype.getTime.call(a); } catch { ta = undefined; }
      try { tb = Date.prototype.getTime.call(b); } catch { tb = undefined; }
      if ((ta === undefined) !== (tb === undefined)) return false;
      if (ta !== undefined && !Object.is(ta, tb)) return false;
    }

    const aIsRe = isRegExpInstance(a);
    const bIsRe = isRegExpInstance(b);
    if (aIsRe || bIsRe) {
      if (!aIsRe || !bIsRe || _reSource.call(a) !== _reSource.call(b) || _reFlags.call(a) !== _reFlags.call(b)) return false;
    }

    const aIsAb = isArrayBufferInstance(a);
    const bIsAb = isArrayBufferInstance(b);
    if (aIsAb || bIsAb) {
      if (!aIsAb || !bIsAb) return false;
      if (a.byteLength !== b.byteLength) return false;
      if (!bytesEqual(new Uint8Array(a), new Uint8Array(b))) return false;
    }

    const aIsSab = isSharedArrayBufferInstance(a);
    const bIsSab = isSharedArrayBufferInstance(b);
    if (aIsSab || bIsSab) {
      if (!aIsSab || !bIsSab) return false;
      if (a.byteLength !== b.byteLength) return false;
      if (!bytesEqual(new Uint8Array(a), new Uint8Array(b))) return false;
    }

    const aIsView = ArrayBuffer.isView(a);
    const bIsView = ArrayBuffer.isView(b);
    const isTypedArrayView = aIsView && !(a instanceof DataView);
    if (aIsView || bIsView) {
      if (!aIsView || !bIsView) return false;
      if (a.byteLength !== b.byteLength) return false;
      if (!bytesEqual(
        new Uint8Array(a.buffer, a.byteOffset, a.byteLength),
        new Uint8Array(b.buffer, b.byteOffset, b.byteLength),
      )) return false;
    }

    const aIsArr = Array.isArray(a);
    const bIsArr = Array.isArray(b);
    if (aIsArr || bIsArr) {
      if (!aIsArr || !bIsArr || a.length !== b.length) return false;
    }

    if (!seen) seen = new Map();
    if (seen.get(a) === b) return true;
    seen.set(a, b);
    // @ref LLP 0019.003#44-child-processes — compare cancellation reasons
    // across call sites, even when the VM stores stack as an enumerable field.
    if (a instanceof Error && (a.name !== b.name || a.message !== b.message ||
        Object.hasOwn(a, "cause") !== Object.hasOwn(b, "cause") ||
        !isDeepStrictEqual(a.cause, b.cause, seen))) return false;

    const aIsMap = isMapInstance(a);
    const bIsMap = isMapInstance(b);
    if (aIsMap || bIsMap) {
      if (!aIsMap || !bIsMap || _mapSize.call(a) !== _mapSize.call(b)) return false;
      for (const [k, v] of Map.prototype.entries.call(a)) {
        if (!Map.prototype.has.call(b, k) || !isDeepStrictEqual(v, Map.prototype.get.call(b, k), seen)) return false;
      }
    }
    const aIsSet = isSetInstance(a);
    const bIsSet = isSetInstance(b);
    if (aIsSet || bIsSet) {
      if (!aIsSet || !bIsSet || _setSize.call(a) !== _setSize.call(b)) return false;
      for (const v of Set.prototype.values.call(a)) {
        if (!Set.prototype.has.call(b, v)) return false;
      }
    }
    const ka = isTypedArrayView
      ? ownEnumerableKeys(a, true).filter((k) => !isArrayIndexKey(k, a.length))
      : ownEnumerableKeys(a);
    const kb = isTypedArrayView
      ? ownEnumerableKeys(b, true).filter((k) => !isArrayIndexKey(k, b.length))
      : ownEnumerableKeys(b);
    if (ka.length !== kb.length) return false;
    for (let i = 0; i < ka.length; i++) {
      const k = ka[i];
      if (!Object.prototype.propertyIsEnumerable.call(b, k) || !isDeepStrictEqual(a[k], b[k], seen)) return false;
    }
    return true;
  }

  // --- node:util ---
  function stripVTControlCharacters(str) {
    return String(str).replace(/\x1b\[[0-9;]*[a-zA-Z]/g, "");
  }
  function styleText(_fmt, str) { return String(str); }
  function utilInspect(val, opts, depth, colors) {
    if (opts && typeof opts === "object") {
      depth = opts.depth;
      colors = opts.colors;
    }
    const items = opts?.maxArrayLength;
    const length = opts?.maxStringLength;
    if (host.inspectHook && opts?.customInspect !== false && val != null &&
        (typeof val === "object" || typeof val === "function")) {
      const fn = host.inspectHook(val,utilInspect.custom);
      if (typeof fn === "function" && fn !== utilInspect) {
        const result = Reflect.apply(fn,val,[depth === undefined ? 2 : depth,
          {depth:2,colors:!!colors,stylize:String,...opts},utilInspect]);
        if (typeof result === "string") return result;
        val = result;
      }
    }
    const text = host.inspect(val, depth === null ? Infinity : (depth ?? 2) + 1, !!colors,
      items === null ? Infinity : items, length === null ? Infinity : length);
    return colors ? text.replace(/\x1b\[(\d+)m([^\x1b]*)\x1b\[0m/g,
      (_,code,s)=>"\x1b["+code+"m"+s+"\x1b["+(code==="1"?"22":"39")+"m") : text;
  }
  utilInspect.custom = Symbol.for("nodejs.util.inspect.custom");
  function utilFormat(...args) {
    return formatWithOptions({}, ...args);
  }
  function formatWithOptions(opts, ...args) {
    if (opts === null || typeof opts !== "object" || Array.isArray(opts)) {
      const err = new TypeError('The "inspectOptions" argument must be an object');
      err.code = "ERR_INVALID_ARG_TYPE";
      throw err;
    }
    if (args.length === 0) return "";
    let i = 0;
    const parts = [];
    if (typeof args[0] === "string") {
      const first = args[i++];
      if (args.length === 1) return first;
      parts.push(first.replace(/%[sdifjoOc%]/g, token => {
        if (token === "%%") return "%";
        if (i >= args.length) return token;
        const v = args[i++];
        if (token === "%c") return "";
        if (token === "%j") {
          try { return String(JSON.stringify(v)); }
          catch (err) {
            if (err instanceof TypeError && /circular|cyclic/i.test(err.message)) return "[Circular]";
            throw err;
          }
        }
        if (token === "%o") return utilInspect(v, { ...opts, depth: 4 });
        if (token === "%O") return utilInspect(v, opts);
        if (token === "%s") {
          if (v !== null && typeof v === "object") {
            return utilInspect(v, { ...opts, colors: false, depth: 0 });
          }
          if (typeof v === "bigint") return String(v) + "n";
          return Object.is(v, -0) ? "-0" : String(v);
        }
        if (typeof v === "symbol") return "NaN";
        if (typeof v === "bigint" && token !== "%f") return String(v) + "n";
        const n = token === "%d" ? Number(v) : token === "%i" ? parseInt(v) : parseFloat(v);
        return Object.is(n, -0) ? "-0" : String(n);
      }));
    }
    for (; i < args.length; i++) {
      parts.push(typeof args[i] === "string" ? args[i] : utilInspect(args[i], opts));
    }
    return parts.join(" ");
  }
  function promisify(fn) {
    if (typeof fn[promisify.custom] === "function") return fn[promisify.custom];
    return function (...args) {
      return new Promise((resolve, reject) => {
        fn.call(this, ...args, (err, val) => (err ? reject(err) : resolve(val)));
      });
    };
  }
  promisify.custom = Symbol.for("nodejs.util.promisify.custom");
  function parseArgs(config = {}) {
    const args = Array.isArray(config.args) ? config.args.slice() : proc.argv.slice(2);
    const options = config.options || {};
    const strict = config.strict !== undefined ? !!config.strict : true;
    const allowPositionals = config.allowPositionals !== undefined ? !!config.allowPositionals : !strict;
    const allowNegative = !!config.allowNegative;
    const shortMap = Object.create(null);
    const values = Object.create(null);
    const positionals = [];
    for (const key of Object.keys(options)) {
      const def = options[key];
      if (def && def.short) shortMap[def.short] = key;
      if (def && Object.hasOwn(def, "default")) values[key] = def.default;
    }
    function recordVal(name, val) {
      const def = options[name];
      if (def && def.multiple) {
        if (!Array.isArray(values[name])) values[name] = [];
        values[name].push(val);
      } else values[name] = val;
    }
    for (let i = 0; i < args.length; i++) {
      const arg = args[i];
      if (arg === "--") { for (let j = i + 1; j < args.length; j++) positionals.push(args[j]); break; }
      if (arg.startsWith("--") && arg.length > 2) {
        const eq = arg.indexOf("=");
        let rawName = eq === -1 ? arg.slice(2) : arg.slice(2, eq);
        const inlineVal = eq === -1 ? undefined : arg.slice(eq + 1);
        let negated = false;
        if (allowNegative && rawName.startsWith("no-") && !Object.hasOwn(options, rawName) && Object.hasOwn(options, rawName.slice(3))) {
          rawName = rawName.slice(3);
          negated = true;
        }
        const def = options[rawName];
        if (!def) {
          if (strict) { const e = new TypeError(`Unknown option '--${rawName}'`); e.code = "ERR_PARSE_ARGS_UNKNOWN_OPTION"; throw e; }
          recordVal(rawName, inlineVal !== undefined ? inlineVal : true);
          continue;
        }
        if (def.type === "string") {
          const val = inlineVal !== undefined ? inlineVal : args[++i];
          if (val === undefined && strict) { const e = new TypeError(`Option '--${rawName}' argument missing`); e.code = "ERR_PARSE_ARGS_INVALID_OPTION_VALUE"; throw e; }
          recordVal(rawName, val);
        } else recordVal(rawName, !negated);
      } else if (arg.startsWith("-") && arg.length > 1) {
        for (let k = 1; k < arg.length; k++) {
          const ch = arg[k];
          const longName = shortMap[ch];
          if (!longName) {
            if (strict) { const e = new TypeError(`Unknown option '-${ch}'`); e.code = "ERR_PARSE_ARGS_UNKNOWN_OPTION"; throw e; }
            recordVal(ch, true);
            continue;
          }
          const def = options[longName];
          if (def.type === "string") {
            const rest = arg.slice(k + 1);
            const val = rest.length > 0 ? rest : args[++i];
            if (val === undefined && strict) { const e = new TypeError(`Option '-${ch}' argument missing`); e.code = "ERR_PARSE_ARGS_INVALID_OPTION_VALUE"; throw e; }
            recordVal(longName, val);
            break;
          } else recordVal(longName, true);
        }
      } else {
        if (!allowPositionals && strict) { const e = new TypeError(`Unexpected argument '${arg}'`); e.code = "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL"; throw e; }
        positionals.push(arg);
      }
    }
    return { values, positionals };
  }

  function getCallSites(frameCount = 10, options) {
    if (typeof frameCount === "object" && !Array.isArray(frameCount)) {
      options = frameCount;
      frameCount = 10;
    }
    function invalid(name, type) {
      const err = new TypeError('The "' + name + '" argument must be of type ' + type);
      err.code = "ERR_INVALID_ARG_TYPE";
      throw err;
    }
    if (typeof frameCount !== "number") invalid("frameCount", "number");
    if (!Number.isInteger(frameCount) || frameCount < 1 || frameCount > 200) {
      const err = new RangeError('The value of "frameCount" must be an integer between 1 and 200');
      err.code = "ERR_OUT_OF_RANGE";
      throw err;
    }
    if (options !== undefined) {
      if (!options || typeof options !== "object" || Array.isArray(options)) invalid("options", "object");
      if (options.sourceMap !== undefined && typeof options.sourceMap !== "boolean")
        invalid("options.sourceMap", "boolean");
    }
    const sites = host.callSites(frameCount);
    return handle._ctx.mapCallSites?.(sites, options?.sourceMap) ?? sites;
  }

  // @ref LLP 0019.003#44-child-processes — use the same errno table as node:os.
  function getSystemErrorName(err) {
    if (typeof err !== "number") throw Object.assign(new TypeError(
      'The "err" argument must be of type number. Received ' + utilInspect(err)), {code:"ERR_INVALID_ARG_TYPE"});
    if (!Number.isSafeInteger(err) || err >= 0) throw Object.assign(new RangeError(
      'The value of "err" is out of range. It must be a negative integer. Received ' + err), {code:"ERR_OUT_OF_RANGE"});
    const errno = modules["node:os"].constants.errno;
    return Object.keys(errno).find(key => errno[key] === -err) ?? "Unknown system error " + err;
  }

  const debugSections = (proc.env.NODE_DEBUG || "").split(",").filter(Boolean).map(part => {
    const escaped = part.replace(/[|\\{}()[\]^$+?.]/g, "\\$&").replace(/\*/g, ".*");
    return new RegExp("^" + escaped + "$", "i");
  });
  function debuglog(section, callback) {
    const name = section.toUpperCase();
    const enabled = debugSections.some(re => re.test(name));
    const write = (...args) => {
      if (enabled) proc.stderr.write(name + " " + proc.pid + ": " + utilFormat(...args) + "\n");
    };
    function log(...args) {
      if (enabled && callback) {
        const fn = callback;
        callback = undefined;
        fn(write);
      }
      write(...args);
    }
    for (const fn of [write, log]) Object.defineProperty(fn, "enabled", {get: () => enabled});
    return log;
  }

  class InvalidArgumentType extends TypeError {
    toString() { return this.name + " [ERR_INVALID_ARG_TYPE]: " + this.message; }
  }
  function argumentTypeError(name, type, value) {
    const arg = name === "last" ? "last argument" : '"' + name + (name.includes(".") ? '" property' : '" argument');
    const received = value == null ? String(value)
      : typeof value === "object" && value.constructor?.name ? "an instance of " + value.constructor.name
      : "type " + typeof value + " (" + utilInspect(value) + ")";
    return Object.assign(new InvalidArgumentType("The " + arg + " must be of type " + type + ". Received " + received),
      {code:"ERR_INVALID_ARG_TYPE"});
  }
  handle._ctx.argumentTypeError = argumentTypeError;
  function callbackify(original) {
    if (typeof original !== "function") throw argumentTypeError("original", "function", original);
    function callbackified(...args) {
      const callback = args.pop();
      if (typeof callback !== "function") throw argumentTypeError("last", "function", callback);
      original.apply(this, args).then(
        value => proc.nextTick(() => callback.call(this, null, value)),
        reason => proc.nextTick(() => callback.call(this,
          reason || Object.assign(new Error("Promise was rejected with falsy value"),
            {code:"ERR_FALSY_VALUE_REJECTION", reason}))));
    }
    const descriptors = Object.getOwnPropertyDescriptors(original);
    if (typeof descriptors.length?.value === "number") descriptors.length.value++;
    if (typeof descriptors.name?.value === "string") descriptors.name.value += "Callbackified";
    Object.defineProperties(callbackified, descriptors);
    return callbackified;
  }

  // The listener must not capture the resource whose lifetime it observes.
  function waitForAbort(signal, weak) {
    return new Promise(resolve => {
      EventEmitter.addAbortListener(signal, () => {
        if (weak.deref() !== undefined) resolve();
      });
    });
  }
  async function aborted(signal, resource) {
    if (!(signal instanceof AbortSignal)) throw eventTypeError("signal");
    if (resource === null || !["object","function"].includes(typeof resource))
      throw argumentTypeError("resource", "object", resource);
    if (!signal.aborted) return waitForAbort(signal, new WeakRef(resource));
  }

  const utilMod = {
    callbackify, aborted,
    getSystemErrorName, debuglog, debug:debuglog,
    getCallSites,
    format: utilFormat, formatWithOptions, inspect: utilInspect, promisify, deprecate: (fn) => fn,
    stripVTControlCharacters, styleText, parseArgs, isDeepStrictEqual,
    inherits(ctor, superCtor) { Object.setPrototypeOf(ctor.prototype, superCtor.prototype); },
    TextEncoder: globalThis.TextEncoder, TextDecoder: globalThis.TextDecoder,
    types: {
      isNativeError: (value) => host.isNativeError(value),
      isUint8Array: (x) => x instanceof Uint8Array,
      isDate: (x) => x instanceof Date,
      isRegExp: (x) => x instanceof RegExp,
      isPromise: (x) => x instanceof Promise,
      isArrayBuffer: (x) => isArrayBufferInstance(x),
    },
  };

  // --- node:assert ---
  function assertionMessage(actual,expected,operator) {
    const left = utilInspect(actual), right = utilInspect(expected);
    if (operator !== "strictEqual") return "Expected " + left + " " + operator + " " + right;
    if (left === right) return "Values have same structure but are not reference-equal:\n\n" + left + "\n";
    const label = "Expected values to be strictly equal:\n";
    if (left.length + right.length <= 14 && !(actual === 0 && expected === 0))
      return label + "\n" + left + " !== " + right + "\n";
    return label + "+ actual - expected\n\n+ " + left + "\n- " + right + "\n";
  }
  class AssertionError extends Error {
    constructor({ actual, expected, operator, message }) {
      super(message || assertionMessage(actual,expected,operator));
      this.name = "AssertionError";
      this.code = "ERR_ASSERTION";
      this.actual = actual;
      this.expected = expected;
      this.operator = operator;
      this.generatedMessage = !message;
    }
  }
  function failure(actual, expected, operator, message) {
    if (message instanceof Error) throw message;
    throw new AssertionError({actual, expected, operator, message});
  }
  function assertFn(cond, msg) { if (!cond) failure(cond, true, "==", msg); }
  assertFn.AssertionError = AssertionError;
  assertFn.ok = assertFn;
  assertFn.ifError = err => {
    if (err != null) failure(err, null, "ifError", "ifError got unwanted exception: " + (err.message || err));
  };
  for (const op of ["match", "doesNotMatch"]) {
    assertFn[op] = (value, pattern, msg) => {
      if (!(pattern instanceof RegExp))
        throw Object.assign(new TypeError("Expected a RegExp"), {code:"ERR_INVALID_ARG_TYPE"});
      const index = pattern.lastIndex;
      const matches = typeof value === "string" && pattern.test(value);
      pattern.lastIndex = index;
      if (typeof value !== "string" || matches !== (op === "match")) failure(value, pattern, op, msg);
    };
  }
  assertFn.equal = (a, b, msg) => {
    if (a != b && !(Number.isNaN(a) && Number.isNaN(b))) failure(a, b, "==", msg);
  };
  assertFn.notEqual = (a, b, msg) => {
    if (a == b || (Number.isNaN(a) && Number.isNaN(b))) failure(a, b, "!=", msg);
  };
  assertFn.strictEqual = (a, b, m) => { if (!Object.is(a, b)) failure(a, b, "strictEqual", m); };
  assertFn.notStrictEqual = (a, b, m) => { if (Object.is(a, b)) failure(a, b, "notStrictEqual", m); };
  assertFn.deepStrictEqual = (a, b, m) => { if (!isDeepStrictEqual(a, b)) failure(a, b, "deepStrictEqual", m); };
  assertFn.notDeepStrictEqual = (a, b, m) => { if (isDeepStrictEqual(a, b)) failure(a, b, "notDeepStrictEqual", m); };
  const noError = Symbol();
  function expectError(actual, expected, operator, message) {
    if (typeof expected === "string") { message = expected; expected = undefined; }
    if (actual === noError) failure(undefined, expected, operator, message);
    if (expected === undefined) return;
    if (expected instanceof RegExp) {
      if (expected.test(String(actual))) return;
    } else if (typeof expected === "function") {
      if (expected.prototype && actual instanceof expected) return;
      if (expected !== Error && !(expected.prototype instanceof Error) && expected(actual) === true) return;
    } else if (expected !== null && typeof expected === "object") {
      const keys = Object.keys(expected);
      if (expected instanceof Error) keys.push("name", "message");
      if (keys.length === 0) {
        const err = new TypeError("Expected a non-empty error matcher");
        err.code = "ERR_INVALID_ARG_VALUE";
        throw err;
      }
      if (actual !== null && typeof actual === "object" && keys.every(key => {
        if (!(key in actual)) return false;
        const value = expected[key];
        return value instanceof RegExp && typeof actual[key] === "string"
          ? value.test(actual[key]) : isDeepStrictEqual(actual[key], value);
      })) return;
    }
    failure(actual, expected, operator, message);
  }
  function unwanted(actual, expected, operator, message) {
    if (actual === noError) return;
    if (typeof expected === "string") { message = expected; expected = undefined; }
    if (expected instanceof RegExp) {
      if (!expected.test(String(actual))) throw actual;
    } else if (typeof expected === "function") {
      if (!(expected.prototype && actual instanceof expected) &&
          (expected === Error || expected.prototype instanceof Error || expected(actual) !== true)) throw actual;
    } else if (expected != null) {
      throw Object.assign(new TypeError("Expected a function or RegExp"),{code:"ERR_INVALID_ARG_TYPE"});
    }
    const type = operator === "doesNotThrow" ? "exception" : "rejection";
    failure(actual,expected,operator,"Got unwanted " + type + (message ? ": " + message : ".") +
      '\nActual message: "' + actual?.message + '"');
  }
  function thrown(fn) {
    if (typeof fn !== "function") throw Object.assign(new TypeError("Expected a function"), {code:"ERR_INVALID_ARG_TYPE"});
    try { fn(); } catch (error) { return error; }
    return noError;
  }
  function rejection(fn) {
    const promise = typeof fn === "function" ? fn() : fn;
    if (!promise || typeof promise.then !== "function") {
      const err = new TypeError("Expected a promise");
      err.code = typeof fn === "function" ? "ERR_INVALID_RETURN_VALUE" : "ERR_INVALID_ARG_TYPE";
      throw err;
    }
    return Promise.resolve(promise).then(() => noError,error => ({error}));
  }
  for (const [sync,asyncName,check] of [
    ["throws","rejects",expectError],["doesNotThrow","doesNotReject",unwanted]
  ]) {
    assertFn[sync] = (fn, expected, message) => check(thrown(fn),expected,sync,message);
    assertFn[asyncName] = async (fn, expected, message) => {
      const result = await rejection(fn);
      check(result === noError ? noError : result.error,expected,asyncName,message);
    };
  }
  assertFn.fail = m => failure(undefined, undefined, "fail", m || "Failed");

  // --- node:readline & node:readline/promises (live line-by-line over streaming stdin/Readable) ---
  class Interface extends EventEmitter {
    constructor(opts) {
      super();
      this.input = opts.input || proc.stdin;
      this.output = opts.output || null;
      this._prompt = opts.prompt !== undefined ? String(opts.prompt) : "> ";
      this._buf = "";
      this._closed = false;
      this._questionQueue = [];
      this._onData = (chunk) => {
        if (this._closed) return;
        this._buf += typeof chunk === "string" ? chunk : Buffer.from(chunk).toString("utf8");
        let idx;
        while ((idx = this._buf.indexOf("\n")) !== -1) {
          let line = this._buf.slice(0, idx);
          if (line.endsWith("\r")) line = line.slice(0, -1);
          this._buf = this._buf.slice(idx + 1);
          this._deliverLine(line);
        }
      };
      this._onEnd = () => {
        if (this._closed) return;
        if (this._buf.length > 0) {
          const line = this._buf.endsWith("\r") ? this._buf.slice(0, -1) : this._buf;
          this._buf = "";
          this._deliverLine(line);
        }
        this.close();
      };
      this.input.on("data", this._onData);
      this.input.on("end", this._onEnd);
    }
    _deliverLine(line) {
      if (this._questionQueue.length > 0) {
        const cb = this._questionQueue.shift();
        cb(line);
      } else {
        this.emit("line", line);
      }
    }
    setPrompt(prompt) { this._prompt = String(prompt); }
    getPrompt() { return this._prompt; }
    prompt() {
      if (!this._closed && this.output && this._prompt) this.output.write(this._prompt);
    }
    write(data) {
      if (!this._closed && data) this._onData(String(data));
    }
    question(query, cb) {
      if (this.output && query) this.output.write(String(query));
      this._questionQueue.push(cb);
    }
    close() {
      if (this._closed) return;
      this._closed = true;
      this.input.off("data", this._onData);
      this.input.off("end", this._onEnd);
      if (typeof this.input.pause === "function") this.input.pause();
      this.emit("close");
    }
    [Symbol.asyncIterator]() {
      const lines = [];
      let closed = this._closed;
      let waiting = null;
      const wake = () => {
        if (!waiting) return;
        const w = waiting;
        waiting = null;
        if (lines.length > 0) w({ value: lines.shift(), done: false });
        else if (closed) w({ value: undefined, done: true });
      };
      this.on("line", (l) => { lines.push(l); wake(); });
      this.on("close", () => { closed = true; wake(); });
      return {
        next() {
          if (lines.length > 0) return Promise.resolve({ value: lines.shift(), done: false });
          if (closed) return Promise.resolve({ value: undefined, done: true });
          return new Promise((resolve) => { waiting = resolve; });
        },
      };
    }
  }
  function createInterface(opts) { return new Interface(opts || {}); }
  function createPromiseInterface(opts) {
    const rl = new Interface(opts || {});
    const origQ = rl.question.bind(rl);
    rl.question = (query) => new Promise((resolve) => origQ(query, resolve));
    return rl;
  }

  // @ref LLP 0019.003#52-http-client — whatwg-url and tr46 use the low-level RFC 3492 codec.
  const ucs2 = {
    decode(text) { return Array.from(text, c => c.codePointAt(0)); },
    encode(points) { return Array.from(points, n => String.fromCodePoint(n)).join(""); },
  };
  const digits = "abcdefghijklmnopqrstuvwxyz0123456789";
  function threshold(k, bias) { return Math.max(1, Math.min(26, k - bias)); }
  function adapt(delta, size, first) {
    let value = Math.floor(delta / (first ? 700 : 2));
    value += Math.floor(value / size);
    let bias = 0;
    while (value > 455) {
      value = Math.floor(value / 35);
      bias += 36;
    }
    return bias + Math.floor(36 * value / (value + 38));
  }
  function bounded(value) {
    if (value > 2147483647) throw new RangeError("Overflow: input needs wider integers to process");
    return value;
  }
  function encodeLabel(text) {
    const points = ucs2.decode(text);
    const basic = points.filter(n => n < 128);
    let result = basic.length ? ucs2.encode(basic) + "-" : "";
    let handled = basic.length, bias = 72, delta = 0, start = 128;
    while (handled < points.length) {
      let next = Infinity;
      for (const n of points) if (n >= start && n < next) next = n;
      delta = bounded(delta + (next - start) * (handled + 1));
      for (const n of points) {
        if (n < next) delta = bounded(delta + 1);
        if (n !== next) continue;
        let q = delta;
        for (let k = 36; ; k += 36) {
          const t = threshold(k, bias);
          if (q < t) break;
          result += digits[t + (q-t) % (36-t)];
          q = Math.floor((q-t) / (36-t));
        }
        result += digits[q];
        bias = adapt(delta, handled + 1, handled === basic.length);
        handled++;
        delta = 0;
      }
      start = next + 1;
      delta++;
    }
    return result;
  }
  function decodeLabel(text) {
    const split = text.lastIndexOf("-");
    const out = split > 0 ? ucs2.decode(text.slice(0,split)) : [];
    if (out.some(n => n >= 128)) throw new RangeError("Illegal input >= 0x80");
    let pos = split > 0 ? split + 1 : 0, bias = 72, index = 0, point = 128;
    while (pos < text.length) {
      const prev = index;
      let weight = 1;
      for (let k = 36; ; k += 36) {
        if (pos >= text.length) throw new RangeError("Invalid input");
        const digit = digits.indexOf(text[pos++].toLowerCase());
        if (digit < 0) throw new RangeError("Invalid input");
        index = bounded(index + digit * weight);
        const t = threshold(k, bias);
        if (digit < t) break;
        weight = bounded(weight * (36 - t));
      }
      const count = out.length + 1;
      bias = adapt(index - prev, count, prev === 0);
      point += Math.floor(index / count);
      index %= count;
      out.splice(index++, 0, point);
    }
    return ucs2.encode(out);
  }
  function mapLabels(value, fn) {
    const offset = value.lastIndexOf("@") + 1;
    return value.slice(0, offset) + value.slice(offset).split(/[.\u3002\uff0e\uff61]/).map(fn).join(".");
  }
  modules["node:punycode"] = {
    ucs2, encode:encodeLabel, decode:decodeLabel,
    toASCII(value) { return mapLabels(value, label => /[^\x00-\x7f]/.test(label) ? "xn--" + encodeLabel(label) : label); },
    toUnicode(value) { return mapLabels(value, label => /^xn--/i.test(label) ? decodeLabel(label.slice(4).toLowerCase()) : label); },
  };

  // --- node:querystring ---
  const qsMod = {
    parse(str, sep = "&", eq = "=") {
      const out = Object.create(null);
      if (!str || typeof str !== "string") return out;
      for (const part of str.split(sep)) {
        if (!part) continue;
        const idx = part.indexOf(eq);
        const k = decodeURIComponent((idx === -1 ? part : part.slice(0, idx)).replace(/\+/g, " "));
        const v = idx === -1 ? "" : decodeURIComponent(part.slice(idx + eq.length).replace(/\+/g, " "));
        if (Object.hasOwn(out, k)) {
          if (Array.isArray(out[k])) out[k].push(v);
          else out[k] = [out[k], v];
        } else out[k] = v;
      }
      return out;
    },
    stringify(obj, sep = "&", eq = "=") {
      if (!obj || typeof obj !== "object") return "";
      const parts = [];
      for (const k of Object.keys(obj)) {
        const v = obj[k];
        if (Array.isArray(v)) {
          for (const item of v) parts.push(encodeURIComponent(k) + eq + encodeURIComponent(String(item)));
        } else if (v !== undefined) {
          parts.push(encodeURIComponent(k) + eq + encodeURIComponent(String(v)));
        }
      }
      return parts.join(sep);
    },
    escape: encodeURIComponent,
    unescape: (s) => decodeURIComponent(String(s).replace(/\+/g, " ")),
  };
  qsMod.decode = qsMod.parse;
  qsMod.encode = qsMod.stringify;

  // Iterable adapters for node:stream.
  const {Readable} = modules["node:stream"];
  function asyncIterator() {
    const stream = this;
    const queue = [], waiting = [];
    let done = this._ended || this.destroyed, err;
    const wake = () => {
      while (waiting.length && (queue.length || done)) {
        const {resolve,reject} = waiting.shift();
        if (err) reject(err);
        else if (queue.length) resolve({ value:queue.shift(), done:false });
        else resolve({ value:undefined, done:true });
      }
    };
    const data = chunk => {
      // An iterator consumes the currently available byte stream as one
      // read. Object mode preserves the producer's chunk boundaries.
      if (!stream.readableObjectMode && stream.readableLength && stream._chunks?.length) {
        const rest = stream.read(stream.readableLength);
        if (rest !== null) chunk = typeof chunk === "string" ? chunk + rest : Buffer.concat([chunk,rest]);
      }
      queue.push(chunk);
      wake();
      // Pull-based sources can stop reading while the consumer processes a chunk.
      if (!waiting.length && stream._queuedStream) stream.pause();
    };
    const end = () => {
      done = true;
      stream.off("data", data).off("end", end).off("close", end).off("error", fail);
      wake();
    };
    const fail = e => { err = e; end(); };
    if (!done) this.on("data", data).on("end", end).on("close", end).on("error", fail);
    return {
      [Symbol.asyncIterator]() { return this; },
      next() {
        return new Promise((resolve, reject) => {
          waiting.push({resolve, reject});
          wake();
          if (waiting.length && stream._paused) stream.resume();
        });
      },
      async return() {
        if (!done) {
          queue.length = 0;
          end();
          stream.destroy();
        }
        return { value:undefined, done:true };
      },
    };
  }
  Object.defineProperty(Readable.prototype, Symbol.asyncIterator, {
    value: asyncIterator, writable: true, configurable: true,
  });
  Readable.from = function (iterable, opts) {
    if (typeof iterable === "string" || Buffer.isBuffer(iterable)) iterable = [iterable];
    const iterator = iterable[Symbol.asyncIterator]?.() || iterable[Symbol.iterator]();
    const r = new Readable({objectMode:true, highWaterMark:1, ...opts});
    r._read = async () => {
      try {
        const {value,done} = await iterator.next();
        if (!done && value === null) throw Object.assign(new TypeError("Invalid null chunk"), {code:"ERR_STREAM_NULL_VALUES"});
        r.push(done ? null : await value);
      } catch (e) {
        r.destroy(e);
      }
    };
    r.destroy = function (err) {
      if (!this.destroyed && !this._eof && iterator.return)
        Promise.resolve().then(() => iterator.return()).catch(e => this.emit("error", e));
      return Readable.prototype.destroy.call(this, err);
    };
    return r;
  };

  // --- node:stream/promises & node:stream/web ---
  function finished(stream, opts, cb) {
    if (typeof opts === "function") { cb = opts; opts = {}; }
    if (typeof cb !== "function") throw Object.assign(new TypeError("Expected a callback"), {code:"ERR_INVALID_ARG_TYPE"});
    const web = handle._ctx.webStreams;
    if (web?.state(stream)) {
      let called = false;
      const cancel = () => {
        called = true;
        unsubscribe();
        opts?.signal?.removeEventListener("abort",abort);
      };
      const settle = err => {
        if (called) return;
        cancel();
        cb(err);
      };
      const abort = () => settle(Object.assign(new Error("The operation was aborted"),
        {name:"AbortError",code:"ABORT_ERR",cause:opts.signal.reason}));
      if (opts?.signal?.aborted) proc.nextTick(abort);
      else opts?.signal?.addEventListener("abort",abort,{once:true});
      const unsubscribe = web.observe(stream,err => proc.nextTick(settle,err));
      return cancel;
    }
    const {Readable, Writable} = modules["node:stream"];
    let reading = opts?.readable ?? (stream instanceof Readable);
    let writing = opts?.writable ?? (stream instanceof Writable);
    if (stream.readableEnded || stream._ended) reading = false;
    if (stream.writableFinished) writing = false;
    let called = false;
    function cleanup() {
      stream.off("error", fail).off("end", end).off("finish", finish).off("close", close);
      opts?.signal?.removeEventListener("abort", abort);
    }
    function done(err) {
      if (called) return;
      called = true;
      if (opts?.cleanup || opts?.signal) cleanup();
      if (err) cb.call(stream, err);
      else cb.call(stream);
    }
    const check = () => {
      if (reading || writing) return;
      if (stream.autoClose && stream._emitClose && !stream.closed) return;
      done();
    };
    const end = () => { reading = false; check(); };
    const finish = () => { writing = false; check(); };
    const close = () => {
      if (stream.errored) done(stream.errored);
      else if (reading || writing) done(Object.assign(new Error("Premature close"), {code:"ERR_STREAM_PREMATURE_CLOSE"}));
      else done();
    };
    const fail = err => done(err);
    const abort = () => done(Object.assign(new Error("The operation was aborted"),
      {name:"AbortError",code:"ABORT_ERR",cause:opts.signal.reason}));
    stream.on("end", end).on("finish", finish).on("close", close);
    if (opts?.error !== false) stream.on("error", fail);
    if (opts?.signal?.aborted) proc.nextTick(abort);
    else opts?.signal?.addEventListener("abort", abort, {once:true});
    if (stream.closed) proc.nextTick(close);
    else if (!reading && !writing) proc.nextTick(check);
    return cleanup;
  }
  function finishedPromise(stream, opts) {
    return new Promise((resolve, reject) => finished(stream, opts, err => err ? reject(err) : resolve()));
  }
  function pipeStreams(streams, cb, opts) {
    if (Array.isArray(streams[0])) streams = streams[0].slice();
    if (streams.length < 2 || typeof cb !== "function")
      throw Object.assign(new TypeError("Expected streams and a callback"), {code:"ERR_INVALID_ARG_TYPE"});
    const graph = handle._ctx.preparePipeline?.(streams,opts);
    if (!streams[0]?.pipe) streams[0] = modules["node:stream"].Readable.from(streams[0]);
    const last = streams.length - 1;
    let remaining = streams.length, error;
    streams.forEach((s, i) => {
      const writing = i > 0 && (i === last || !graph?.consumes.has(i));
      finished(s, {readable:i < last, writable:writing, signal:opts?.signal}, err => {
        if (err && !error) {
          error = err;
          graph?.abort(err);
          for (const other of streams) if (!other.destroyed) other.destroy?.(err);
        }
        if (!--remaining) cb(error,graph?.value);
      });
    });
    for (let i = 0; i < last; i++)
      if (!graph?.consumes.has(i+1)) streams[i].pipe(streams[i+1]);
    return graph?.destination ?? streams[last];
  }
  function pipeline(...streams) {
    const cb = streams.pop();
    return pipeStreams(streams, cb);
  }
  function pipelinePromise(...streams) {
    const dest = streams[streams.length-1];
    const opts = streams.length > 1 && typeof dest !== "function" && !dest?.write &&
      !handle._ctx.webStreams?.isWritableStream(dest) && !handle._ctx.webStreams?.isWritableStream(dest?.writable)
      ? streams.pop() : undefined;
    return new Promise((resolve, reject) => pipeStreams(streams, (err,value) => err ? reject(err) : resolve(value), opts));
  }
  const streamWeb = {
    ReadableStream: globalThis.ReadableStream,
    WritableStream: globalThis.WritableStream,
    TransformStream: globalThis.TransformStream,
    TextDecoderStream: globalThis.TextDecoderStream,
    TextEncoderStream: globalThis.TextEncoderStream,
    ByteLengthQueuingStrategy: globalThis.ByteLengthQueuingStrategy,
    CountQueuingStrategy: globalThis.CountQueuingStrategy,
  };
  for (const name of ["ReadableStreamDefaultReader","ReadableStreamDefaultController","ReadableStreamBYOBReader",
    "ReadableStreamBYOBRequest","ReadableByteStreamController","WritableStreamDefaultController",
    "WritableStreamDefaultWriter","TransformStreamDefaultController","CompressionStream","DecompressionStream"]) {
    if (globalThis[name]) streamWeb[name] = globalThis[name];
  }

  function toDecoderBytes(buf) {
    if (ArrayBuffer.isView(buf)) return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
    if (buf instanceof ArrayBuffer) return new Uint8Array(buf);
    return Buffer.from(buf);
  }

  function concatPending(pending, bytes) {
    if (!pending || pending.length === 0) return bytes;
    if (bytes.length === 0) return pending;
    const out = new Uint8Array(pending.length + bytes.length);
    out.set(pending, 0);
    out.set(bytes, pending.length);
    return out;
  }

  class StringDecoder {
    constructor(enc = "utf8") {
      this.encoding = normEnc(enc);
      this._td = this.encoding === "utf8" ? new TextDecoder("utf-8", { ignoreBOM: true }) : null;
      this._pending = null;
    }
    write(buf) {
      if (typeof buf === "string") return buf;
      const bytes = toDecoderBytes(buf);
      if (this.encoding === "utf8") {
        if (bytes.length === 0) return "";
        return this._td.decode(bytes, { stream: true });
      }
      if (this.encoding === "base64" || this.encoding === "base64url") {
        const all = concatPending(this._pending, bytes);
        const rem = all.length % 3;
        const emitLen = all.length - rem;
        this._pending = rem > 0 ? all.slice(emitLen) : null;
        if (emitLen === 0) return "";
        return new Buffer(all.buffer, all.byteOffset, emitLen).toString(this.encoding);
      }
      if (this.encoding === "utf16le") {
        const all = concatPending(this._pending, bytes);
        let emitLen = all.length & ~1;
        if (emitLen >= 2) {
          const lastUnit = all[emitLen - 2] | (all[emitLen - 1] << 8);
          if (lastUnit >= 0xd800 && lastUnit <= 0xdbff) emitLen -= 2;
        }
        this._pending = emitLen < all.length ? all.slice(emitLen) : null;
        if (emitLen === 0) return "";
        return new Buffer(all.buffer, all.byteOffset, emitLen).toString("utf16le");
      }
      return new Buffer(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString(this.encoding);
    }
    end(buf) {
      let prefix = "";
      if (typeof buf === "string") {
        prefix = buf;
        buf = undefined;
      }
      if (this.encoding === "utf8") {
        if (buf === undefined) return prefix + this._td.decode(undefined, { stream: false });
        const bytes = toDecoderBytes(buf);
        return prefix + this._td.decode(bytes, { stream: false });
      }
      if (this.encoding === "base64" || this.encoding === "base64url") {
        const bytes = buf === undefined ? new Uint8Array(0) : toDecoderBytes(buf);
        const all = concatPending(this._pending, bytes);
        this._pending = null;
        if (all.length === 0) return prefix;
        return prefix + new Buffer(all.buffer, all.byteOffset, all.length).toString(this.encoding);
      }
      if (this.encoding === "utf16le") {
        const bytes = buf === undefined ? new Uint8Array(0) : toDecoderBytes(buf);
        const all = concatPending(this._pending, bytes);
        this._pending = null;
        if (all.length < 2) return prefix;
        return prefix + new Buffer(all.buffer, all.byteOffset, all.length).toString("utf16le");
      }
      return prefix + (buf !== undefined ? this.write(buf) : "");
    }
  }

  // @ref LLP 0019.003#4-scheduling — readline and TTY streams write the same
  // control sequences and propagate the destination's backpressure.
  function control(stream, text, callback) {
    if (callback !== undefined && typeof callback !== "function") throw eventTypeError("callback");
    if (stream == null || !text) {
      if (callback) proc.nextTick(callback, null);
      return true;
    }
    return stream.write(text, callback);
  }
  function clearLine(stream, direction, callback) {
    return control(stream, direction < 0 ? "\x1b[1K" : direction > 0 ? "\x1b[0K" : "\x1b[2K", callback);
  }
  function clearScreenDown(stream, callback) { return control(stream, "\x1b[0J", callback); }
  function moveCursor(stream, dx, dy, callback) {
    let text = "";
    if (dx) text += "\x1b[" + Math.abs(dx) + (dx < 0 ? "D" : "C");
    if (dy) text += "\x1b[" + Math.abs(dy) + (dy < 0 ? "A" : "B");
    return control(stream, text, callback);
  }
  function cursorTo(stream, x, y, callback) {
    if (typeof y === "function") { callback = y; y = undefined; }
    if (Number.isNaN(x) || Number.isNaN(y))
      throw Object.assign(new TypeError("Invalid cursor coordinate"), {code:"ERR_INVALID_ARG_VALUE"});
    const row = typeof y === "number";
    if (typeof x !== "number") {
      if (row) throw Object.assign(new TypeError("Cannot set cursor row without setting its column"),
        {code:"ERR_INVALID_CURSOR_POS"});
      return control(stream, "", callback);
    }
    return control(stream, "\x1b[" + (row ? (y+1) + ";" + (x+1) + "H" : (x+1) + "G"), callback);
  }
  function colorDepth(env = proc.env) {
    if (env.FORCE_COLOR !== undefined) {
      switch (String(env.FORCE_COLOR)) {
        case "": case "true": case "1": return 4;
        case "2": return 8;
        case "3": return 24;
        default: return 1;
      }
    }
    if (env.NODE_DISABLE_COLORS !== undefined || env.NO_COLOR !== undefined || env.TERM === "dumb") return 1;
    if (env.TMUX) return 24;
    if (env.CI !== undefined) {
      if (env.GITHUB_ACTIONS !== undefined || env.CIRCLECI !== undefined) return 24;
      if (env.TRAVIS !== undefined || env.GITLAB_CI !== undefined || env.APPVEYOR !== undefined ||
          env.BUILDKITE !== undefined || env.DRONE !== undefined || env.CI_NAME === "codeship") return 8;
      return 1;
    }
    if (env.TEAMCITY_VERSION) return /^(?:9\.(?!0\.)\d+\.|\d{2,}\.)/.test(env.TEAMCITY_VERSION) ? 4 : 1;
    switch (env.TERM_PROGRAM) {
      case "iTerm.app": return parseInt(env.TERM_PROGRAM_VERSION, 10) >= 3 ? 24 : 8;
      case "HyperTerm": case "MacTerm": return 24;
      case "Apple_Terminal": return 8;
    }
    const term = String(env.TERM || "").toLowerCase();
    if (env.COLORTERM === "truecolor" || env.COLORTERM === "24bit" || term === "truecolor" || term === "xterm-kitty") return 24;
    if (/^xterm-256/.test(term)) return 8;
    if (env.COLORTERM || /^(ansi|color|console|cygwin|linux|rxvt|screen|vt100|vt220|xterm|konsole|gnome|putty|st$)|color/.test(term)) return 4;
    return 1;
  }
  function isatty(fd) { return Number.isInteger(fd) && fd >= 0 && fd <= 2 && host.isTty(fd); }
  function validateTerminal(fd, input) {
    if (!Number.isInteger(fd) || fd < 0 || fd > 0x7fffffff)
      throw Object.assign(new RangeError('"fd" must be a positive integer: ' + String(fd)), {code:"ERR_INVALID_FD"});
    if (!isatty(fd) || input !== (fd === 0)) {
      const info = {code:"EINVAL", message:"invalid argument", errno:-22, syscall:"uv_tty_init"};
      throw Object.assign(new Error("TTY initialization failed: uv_tty_init returned EINVAL (invalid argument)"),
        {name:"SystemError", code:"ERR_TTY_INIT_FAILED", info});
    }
  }
  // @ref LLP 0019.001#31-process--tty-ownership-exact-terminal-is-sole-owner — use
  // the existing input owner and output sinks, including after snapshot restore.
  function ReadStream(fd) {
    validateTerminal(fd, true);
    return proc.stdin;
  }
  Object.setPrototypeOf(ReadStream.prototype, Readable.prototype);
  function WriteStream(fd) {
    validateTerminal(fd, false);
    const output = fd === 1 ? proc.stdout : proc.stderr;
    const stream = Reflect.construct(modules["node:stream"].Writable,
      [{write(bytes, encoding, done) { output.write(bytes, encoding, done); }}], new.target || WriteStream);
    stream.fd = fd;
    stream.isTTY = true;
    stream.columns = output.columns;
    stream.rows = output.rows;
    return stream;
  }
  const outputProto = WriteStream.prototype;
  Object.setPrototypeOf(outputProto, modules["node:stream"].Writable.prototype);
  Object.assign(outputProto, {
    isTTY:true,
    getColorDepth:colorDepth,
    hasColors(count, env) {
      if (arguments.length === 0 || arguments.length === 1 && (count === undefined || count && typeof count === "object")) {
        env = count;
        count = 16;
      }
      if (typeof count !== "number") {
        const actual = count == null ? String(count) : "type " + typeof count + " (" + utilInspect(count) + ")";
        throw Object.assign(new TypeError('The "count" argument must be of type number. Received ' + actual),
          {code:"ERR_INVALID_ARG_TYPE"});
      }
      if (!Number.isSafeInteger(count) || count < 2) {
        const rule = Number.isInteger(count) ? ">= 2 && <= 9007199254740991" : "an integer";
        throw Object.assign(new RangeError('The value of "count" is out of range. It must be ' + rule + ". Received " + count),
          {code:"ERR_OUT_OF_RANGE"});
      }
      return count <= 2 ** this.getColorDepth(env);
    },
    getWindowSize() { return [this.columns, this.rows]; },
    cursorTo(...args) { return modules["node:readline"].cursorTo(this, ...args); },
    moveCursor(...args) { return modules["node:readline"].moveCursor(this, ...args); },
    clearLine(...args) { return modules["node:readline"].clearLine(this, ...args); },
    clearScreenDown(...args) { return modules["node:readline"].clearScreenDown(this, ...args); },
  });
  function refreshTerminals() {
    function refresh(stream, base, terminal) {
      const current = Object.getPrototypeOf(stream);
      if (current === (stream.isTTY ? base : terminal))
        Object.setPrototypeOf(stream, stream.isTTY ? terminal : base);
    }
    const base = modules["node:stream"].Writable.prototype;
    refresh(proc.stdout, base, outputProto);
    refresh(proc.stderr, base, outputProto);
    refresh(proc.stdin, Readable.prototype, ReadStream.prototype);
  }
  refreshTerminals();
  handle._ctx.refreshTerminals = refreshTerminals;
  const ttyMod = { isatty, ReadStream, WriteStream };
  // @ref LLP 0019.003#45-worker-threads — pool timings use a fixed number of bins
  // per power of two. Store counts instead of retaining every task duration.
  function histogramRange(name) {
    throw Object.assign(new RangeError(name + " is out of range"), {code:"ERR_OUT_OF_RANGE"});
  }
  class RecordableHistogram {
    constructor({lowest = 1, highest = Number.MAX_SAFE_INTEGER, figures = 3} = {}) {
      lowest = Number(lowest);
      highest = Number(highest);
      if (!Number.isSafeInteger(lowest) || lowest < 1) histogramRange("lowest");
      if (!Number.isSafeInteger(highest) || highest < 2 * lowest) histogramRange("highest");
      if (!Number.isInteger(figures) || figures < 1 || figures > 5) histogramRange("figures");
      this._unit = Math.floor(Math.log2(lowest));
      this._bits = Math.ceil(Math.log2(10 ** figures));
      this._limit = 2 ** Math.max(this._unit + this._bits + 1, 1 + Math.floor(Math.log2(highest)));
      this.reset();
    }
    reset() {
      this._bins = new Map();
      this._count = this._max = this._sum = this._exceeds = 0;
      this._min = Infinity;
      this._last = undefined;
    }
    record(value) {
      if (typeof value === "bigint") value = Number(value);
      if (typeof value !== "number")
        throw Object.assign(new TypeError("Value must be a number or bigint"), {code:"ERR_INVALID_ARG_TYPE"});
      if (!Number.isSafeInteger(value) || value < 1) histogramRange("val");
      this._record(value,1);
    }
    _record(value, count) {
      if (value >= this._limit) { this._exceeds += count; return; }
      const width = 2 ** Math.max(this._unit,Math.floor(Math.log2(value)) - this._bits);
      const low = Math.floor(value / width) * width;
      let bin = this._bins.get(low);
      if (!bin) {
        bin = {low, high:low + width - 1, center:low + Math.floor(width / 2), count:0};
        this._bins.set(low,bin);
      }
      bin.count += count;
      this._count += count;
      this._min = Math.min(this._min,low);
      this._max = Math.max(this._max,bin.high);
      this._sum += bin.center * count;
    }
    recordDelta() {
      const now = host.hrTimeNs();
      if (this._last !== undefined) this.record(Math.max(1, Math.floor(now - this._last)));
      this._last = now;
    }
    add(other) {
      if (!(other instanceof RecordableHistogram)) throw new TypeError("Expected a histogram");
      for (const bin of other._bins.values()) this._record(bin.low,bin.count);
    }
    get count() { return this._count; }
    get min() { return this._count ? this._min : Number(this.minBigInt); }
    get max() { return this._max; }
    get exceeds() { return this._exceeds; }
    get mean() { return this._sum / this._count; }
    get stddev() {
      let sum = 0;
      const mean = this.mean;
      for (const bin of this._bins.values()) sum += (bin.center - mean) ** 2 * bin.count;
      return Math.sqrt(sum / this._count);
    }
    get countBigInt() { return BigInt(this.count); }
    get minBigInt() { return this._count ? BigInt(this._min) : 9223372036854775807n; }
    get maxBigInt() { return BigInt(this._max); }
    get exceedsBigInt() { return BigInt(this.exceeds); }
    _sorted() { return Array.from(this._bins.values()).sort((a,b) => a.low - b.low); }
    percentile(p) {
      if (!(p > 0 && p <= 100)) histogramRange("percentile");
      let rank = Math.max(1,Math.round(p * this.count / 100));
      for (const bin of this._sorted()) if ((rank -= bin.count) <= 0) return bin.high;
      return 0;
    }
    percentileBigInt(p) { return BigInt(this.percentile(p)); }
    get percentiles() {
      const map = new Map();
      let count = 0, p = 0, last = 0;
      for (const bin of this._sorted()) {
        count += bin.count;
        last = bin.low;
        while (p < 100 && p * this.count <= 100 * count) {
          map.set(p,last);
          if (count === this.count) break;
          p = (p + 100) / 2;
        }
      }
      return map.set(100,last);
    }
    get percentilesBigInt() { return new Map(Array.from(this.percentiles, ([p,n])=>[p,BigInt(n)])); }
    toJSON() {
      const {count,min,max,mean,exceeds,stddev,percentiles} = this;
      return {count,min,max,mean,exceeds,stddev,percentiles:Object.fromEntries(percentiles)};
    }
  }
  const perfHooks = { createHistogram: options => new RecordableHistogram(options), performance: globalThis.performance, Performance: globalThis.Performance };
  for (const key of ["PerformanceEntry","PerformanceMark","PerformanceMeasure","PerformanceObserver",
    "PerformanceObserverEntryList","PerformanceResourceTiming"]) {
    if (globalThis[key]) perfHooks[key] = globalThis[key];
  }

  modules["node:util"] = utilMod;
  let warnedSys = false;
  Object.defineProperty(modules, "node:sys", {
    enumerable: true,
    get() {
      if (!warnedSys) {
        warnedSys = true;
        proc.nextTick(() => proc.emitWarning("[DEP0025] sys is deprecated. Use `node:util` instead."));
      }
      return utilMod;
    },
  });
  modules["node:util/types"] = utilMod.types;
  function strict(...args) { return assertFn(...args); }
  assertFn.strict = Object.assign(strict, assertFn, {
    equal: assertFn.strictEqual, notEqual: assertFn.notStrictEqual,
    deepEqual: assertFn.deepStrictEqual, notDeepEqual: assertFn.notDeepStrictEqual, strict,
  });
  modules["node:assert"] = assertFn;
  modules["node:assert/strict"] = strict;
  function emitKeypressEvents(stream) {
    if (!stream || stream._keypressAttached) return;
    stream._keypressAttached = true;
    stream.on("data", (chunk) => {
      const s = typeof chunk === "string" ? chunk : Buffer.from(chunk).toString("utf8");
      for (let i = 0; i < s.length; i++) {
        const ch = s[i];
        if (ch === "\x1b" && s[i + 1] === "[" && i + 2 < s.length) {
          const code = s[i + 2];
          const names = { A: "up", B: "down", C: "right", D: "left", H: "home", F: "end" };
          stream.emit("keypress", undefined, { sequence: s.slice(i, i + 3), name: names[code] || "escape", ctrl: false, meta: false, shift: false });
          i += 2;
        } else if (ch === "\r" || ch === "\n") {
          stream.emit("keypress", ch, { sequence: ch, name: ch === "\r" ? "return" : "enter", ctrl: false, meta: false, shift: false });
        } else if (ch === "\x7f" || ch === "\b") {
          stream.emit("keypress", ch, { sequence: ch, name: "backspace", ctrl: false, meta: false, shift: false });
        } else if (ch === "\t") {
          stream.emit("keypress", ch, { sequence: ch, name: "tab", ctrl: false, meta: false, shift: false });
        } else if (ch.charCodeAt(0) < 32) {
          const name = String.fromCharCode(ch.charCodeAt(0) + 96);
          stream.emit("keypress", ch, { sequence: ch, name, ctrl: true, meta: false, shift: false });
        } else {
          stream.emit("keypress", ch, { sequence: ch, name: ch.toLowerCase(), ctrl: false, meta: false, shift: ch !== ch.toLowerCase() });
        }
      }
    });
  }

  modules["node:readline"] = { Interface, createInterface, emitKeypressEvents, cursorTo, moveCursor, clearLine, clearScreenDown };
  modules["node:readline/promises"] = { Interface, createInterface: createPromiseInterface, emitKeypressEvents };
  modules["node:querystring"] = qsMod;
  modules["node:perf_hooks"] = perfHooks;
  modules["node:stream/web"] = streamWeb;
  modules["node:stream"].finished = finished;
  modules["node:stream"].pipeline = pipeline;
  modules["node:stream/promises"] = modules["node:stream"].promises = { pipeline:pipelinePromise, finished:finishedPromise };
  modules["node:string_decoder"] = { StringDecoder };
  modules["node:tty"] = ttyMod;
  modules["node:console"] = globalThis.console;

  // @ref LLP 0019.003#3-built-in-identity-and-discovery — discovery sees only installed modules.
  function isBuiltin(id) {
    if (typeof id !== "string" || id === "sqlite" || id === "test") return false;
    return Object.hasOwn(handle._ctx.modules, id.startsWith("node:") ? id : "node:" + id);
  }

  function getBuiltinModule(id) {
    if (typeof id !== "string") {
      const err = new TypeError('The "id" argument must be of type string');
      err.code = "ERR_INVALID_ARG_TYPE";
      throw err;
    }
    if (!isBuiltin(id)) return undefined;
    return handle._ctx.modules[id.startsWith("node:") ? id : "node:" + id];
  }
  proc.getBuiltinModule = getBuiltinModule;

  function createRequire(baseUrl) {
    const basePath = baseUrl
      ? (baseUrl instanceof URL || /^file:/i.test(String(baseUrl)) ? fileURLToPath(baseUrl) : String(baseUrl))
      : null;
    const baseDir = basePath ? pathDirname(basePath) : host.cwd();
    function req(spec) {
      const builtin = getBuiltinModule(spec);
      if (builtin !== undefined) return builtin;
      if (spec.startsWith("node:")) {
        const err = new Error("No such built-in module: " + spec);
        err.code = "ERR_UNKNOWN_BUILTIN_MODULE";
        throw err;
      }
      if (spec.endsWith(".json")) {
        return JSON.parse(readFileSync(pathResolve(baseDir, spec), "utf8"));
      }
      const err = new Error("Cannot find module '" + spec + "'");
      err.code = "MODULE_NOT_FOUND";
      throw err;
    }
    if (globalThis.__ibex_snapshotting) {
      req.main = null;
      req.module = { id: ".", filename: "" };
    } else {
      const mod = { id: ".", filename: proc.argv[1] || "" };
      req.main = mod;
      req.module = mod;
    }
    return req;
  }
  function Module(id = "", parent) {
    this.id = id;
    this.path = pathDirname(id);
    this.exports = {};
    this.filename = null;
    this.loaded = false;
    this.children = [];
    Object.defineProperty(this, "parent", { value: parent, writable: true, configurable: true });
    if (parent && parent.children) parent.children.push(this);
  }
  Module.prototype.require = function(spec) {
    return Module.createRequire(this.filename || pathResolve(this.id))(spec);
  };
  Object.assign(Module, { Module, createRequire, isBuiltin });
  modules["node:module"] = Module;
  // Optional shims have already registered. Freeze the name table, keeping exports mutable.
  for (const key of ["process", "Buffer", "Ibex", "__ibex_drain_ticks", "__ibex_node_modules",
    "__ibex_http_server_handle", "__ibex_main_url", "__ibex_cli_handle"]) {
    if (Object.getOwnPropertyDescriptor(globalThis, key)?.configurable)
      Object.defineProperty(globalThis, key, {enumerable: false});
  }
  Object.freeze(modules);
  Module.builtinModules = Object.freeze(Object.keys(modules)
    .map((key) => key === "node:sqlite" || key === "node:test" ? key : key.slice(5)).sort());
}
