// Pure-JS Tier 1 Node utility modules: util, perf_hooks,
// stream/web, stream/promises, string_decoder, tty, console, module (`LLP 0019`).

export function init(host, handle, listenerAccess, comparisons) {
  const {Date, queueMicrotask, URL} = globalThis;
  // The Web Crypto getter checks a private field, even on objects with
  // a replaced prototype. Never consult a caller's own 'type' property.
  const cryptoType = typeof CryptoKey === "function" &&
    Object.getOwnPropertyDescriptor(CryptoKey.prototype,"type").get;
  const { isDeepStrictEqual, isArrayBufferInstance, isSharedArrayBufferInstance, collectionKind, isPromise } = comparisons;
  const { viewType } = handle._ctx;
  const { Buffer, EventEmitter, proc, normEnc, modules, pathDirname, pathResolve, fileURLToPath, readFileSync } = handle._ctx;

  const eventTypeError = what => Object.assign(new TypeError("Invalid " + what), {code:"ERR_INVALID_ARG_TYPE"});
  if (listenerAccess) {
    listenerAccess.enableSignalProxies(host.isProxy);
    // @ref LLP 0019.003#4-scheduling — let every listener finish before
    // routing a thrown value or rejected callback to uncaughtException.
    listenerAccess.reportErrorsWith(error => proc.nextTick(() => { throw error; }));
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

  // --- node:util ---
  const {utilInspect, utilFormat, formatWithOptions, stripVTControlCharacters, styleText} = handle._ctx.formatters;
  handle._ctx.colorDepth = colorDepth;
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — promisifying an
  // adapter twice must return the same function, including package hooks.
  const customPromise = Symbol.for("nodejs.util.promisify.custom");
  function markPromise(fn) {
    Object.defineProperty(fn,customPromise,{value:fn, configurable:true});
    return fn;
  }
  function promisify(fn) {
    if (typeof fn !== "function") throw argumentTypeError("original","function",fn);
    const custom = fn[customPromise];
    if (custom) {
      if (typeof custom !== "function") throw argumentTypeError("util.promisify.custom","function",custom);
      return markPromise(custom);
    }
    function wrapper(...args) {
      return new Promise((resolve, reject) => {
        args.push((err, val) => err ? reject(err) : resolve(val));
        const result = Reflect.apply(fn,this,args);
        if (result instanceof Promise && !proc.noDeprecation)
          proc.emitWarning("Calling promisify on a function that returns a Promise is likely a mistake.",
            "DeprecationWarning","DEP0174");
      });
    }
    Object.setPrototypeOf(wrapper,Object.getPrototypeOf(fn));
    // Copy accessors without evaluating them. Functions may carry symbols,
    // lazy properties, a prototype and a custom length or name.
    const properties = Object.getOwnPropertyDescriptors(fn);
    // Ibex can materialize a function's prototype on its first lookup.
    if (!Object.hasOwn(properties,"prototype")) {
      const proto = Object.getOwnPropertyDescriptor(fn,"prototype");
      if (proto) properties.prototype = proto;
    }
    delete properties[customPromise];
    return markPromise(Object.defineProperties(wrapper,properties));
  }
  promisify.custom = customPromise;

  const warnings = new Set();
  function deprecate(fn, message, code) {
    if (proc.noDeprecation) return fn;
    if (code !== undefined && typeof code !== "string") throw argumentTypeError("code","string",code);
    let warned = false;
    function deprecated(...args) {
      if (!warned) {
        warned = true;
        if (code === undefined || !warnings.has(code)) {
          if (code !== undefined) warnings.add(code);
          proc.emitWarning(message,"DeprecationWarning",code,deprecated);
        }
      }
      if (new.target) return Reflect.construct(fn,args,new.target);
      return Reflect.apply(fn,this,args);
    }
    Object.setPrototypeOf(deprecated,fn);
    if (fn.prototype) deprecated.prototype = fn.prototype;
    Object.defineProperty(deprecated,"length",{value:fn.length,configurable:true});
    return deprecated;
  }
  function inherits(ctor, superCtor) {
    if (ctor == null) throw argumentTypeError("ctor","function",ctor);
    if (superCtor == null) throw argumentTypeError("superCtor","function",superCtor);
    if (superCtor.prototype === undefined) throw argumentTypeError("superCtor.prototype","object",undefined);
    Object.defineProperty(ctor,"super_",{value:superCtor,configurable:true,writable:true});
    Object.setPrototypeOf(ctor.prototype,superCtor.prototype);
  }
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

  let debugSections;
  function configureDebug() {
    debugSections = (proc.env.NODE_DEBUG || "").split(",").filter(Boolean).map(part => {
      const escaped = part.replace(/[|\\{}()[\]^$+?.]/g, "\\$&").replace(/\*/g, ".*");
      return new RegExp("^" + escaped + "$", "i");
    });
  }
  configureDebug();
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
      : typeof value === "function" ? "function " + value.name
      : typeof value === "object" && value.constructor?.name ? "an instance of " + value.constructor.name
      : "type " + typeof value + " (" + utilInspect(value) + ")";
    const expected = type.startsWith("one of ") || type.startsWith("an instance of ") ||
      type === "a safe integer" ? type : "of type " + type;
    return Object.assign(new InvalidArgumentType("The " + arg + " must be " + expected + ". Received " + received),
      {code:"ERR_INVALID_ARG_TYPE"});
  }
  handle._ctx.argumentTypeError = argumentTypeError;
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — query on each
  // call so snapshots and workers measure their own process and thread.
  if (host.osQuery) {
    function cpuSample(query, previous) {
      if (previous) {
        if (typeof previous !== "object" || Array.isArray(previous))
          throw argumentTypeError("prevValue","object",previous);
        for (const field of ["user","system"]) {
          const value = previous[field];
          const key = "prevValue." + field;
          if (typeof value !== "number") throw argumentTypeError(key,"number",value);
          if (!(value >= 0 && value <= Number.MAX_SAFE_INTEGER)) {
            throw Object.assign(new RangeError("The property '" + key + "' is invalid. Received " + value),
              {code:"ERR_INVALID_ARG_VALUE"});
          }
        }
      }
      const [user,system] = host.osQuery(query);
      return previous ? {user:user-previous.user, system:system-previous.system} : {user,system};
    }
    proc.cpuUsage = function cpuUsage(previous) { return cpuSample("cpuUsage",previous); };
    proc.threadCpuUsage = function threadCpuUsage(previous) { return cpuSample("threadCpuUsage",previous); };
    proc.resourceUsage = function resourceUsage() {
      const [userCPUTime,systemCPUTime,maxRSS,sharedMemorySize,unsharedDataSize,unsharedStackSize,
        minorPageFault,majorPageFault,swappedOut,fsRead,fsWrite,ipcSent,ipcReceived,signalsCount,
        voluntaryContextSwitches,involuntaryContextSwitches] = host.osQuery("resourceUsage");
      return {userCPUTime,systemCPUTime,maxRSS,sharedMemorySize,unsharedDataSize,unsharedStackSize,
        minorPageFault,majorPageFault,swappedOut,fsRead,fsWrite,ipcSent,ipcReceived,signalsCount,
        voluntaryContextSwitches,involuntaryContextSwitches};
    };
    proc.availableMemory = function availableMemory() { return host.osQuery("availableMemory"); };
    proc.constrainedMemory = function constrainedMemory() { return host.osQuery("constrainedMemory"); };
  }
  if (handle._ctx.standalone) {
    function toggleRef(target,key) {
      if (target == null) return;
      const fn = target[Symbol.for("nodejs." + key)] || target[key];
      if (typeof fn === "function") Reflect.apply(fn,target,[]);
    }
    proc.ref = function ref(target) { toggleRef(target,"ref"); };
    proc.unref = function unref(target) { toggleRef(target,"unref"); };
  }
  // @ref LLP 0019.003#44-child-processes — preserve the public method's
  // return value and errno fields even for callers probing with signal 0.
  if (host.processKill) {
    proc._kill = (pid,signal) => host.processKill(Number(pid),signal);
    proc.kill = function kill(pid,signal) {
      if (pid != (pid | 0)) throw argumentTypeError("pid","number",pid);
      if (signal !== (signal | 0)) {
        const name = signal || "SIGTERM";
        const signals = modules["node:os"].constants.signals;
        if (!Object.hasOwn(signals,name)) {
          const label = typeof name === "string" ? name : utilInspect(name);
          throw Object.assign(new TypeError("Unknown signal: " + label),{code:"ERR_UNKNOWN_SIGNAL"});
        }
        signal = signals[name];
      }
      const errno = proc._kill(pid,signal);
      if (errno) {
        const code = getSystemErrorName(errno);
        throw Object.assign(new Error("kill " + code),{errno,code,syscall:"kill"});
      }
      return true;
    };
  }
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

  // @ref LLP 0019.003#6-source-loader — namespace identity cannot be
  // established from a user-controlled Symbol.toStringTag.
  const moduleNamespaces = handle._ctx.moduleNamespaces = new WeakSet();
  const processEnv = handle._ctx.proc.env;
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — the API and
  // startup flags share Node's quoting rules. An unterminated quote
  // consumes just its first line, so subsequent assignments still work.
  function parseEnv(content) {
    if (typeof content !== "string") throw argumentTypeError("content","string",content);
    const text = content.replace(/\r/g,"");
    const entries = new Map();
    const trim = s => s.replace(/^[ \t]+|[ \t]+$/g,"");
    function lineEnd(start) {
      const end = text.indexOf("\n",start);
      return end < 0 ? text.length : end;
    }
    let next = 0;
    while (next < text.length) {
      const start = next;
      const end = lineEnd(start);
      next = end + 1;
      const line = text.slice(start,end);
      const equal = line.indexOf("=");
      if (equal < 0) continue;
      let key = trim(line.slice(0,equal));
      if (!key || key[0] === "#") continue;
      let offset = start + equal + 1;
      // An immediate newline gives an empty value. Once horizontal
      // whitespace starts, Node skips blank lines before the value.
      if (offset < end)
        while (text[offset] === " " || text[offset] === "\t" || text[offset] === "\n") offset++;
      const quote = text[offset];
      const limit = offset > end ? lineEnd(offset) : end;
      // Node consumes the export prefix when it starts parsing a value.
      // An empty assignment has no value token, even at end of file.
      if (offset < limit && key.startsWith("export ")) key = trim(key.slice(7));
      next = limit + 1;
      let value = text.slice(offset,limit);
      if (quote === "'" || quote === '"' || quote === "\x60") {
        const body = offset + 1;
        const close = text.indexOf(quote,body);
        if (close >= 0) {
          value = text.slice(body,close);
          if (quote === '"') value = value.replace(/\\n/g,"\n");
          next = lineEnd(close+1) + 1;
        }
      } else {
        const comment = value.indexOf("#");
        value = trim(comment < 0 ? value : value.slice(0,comment));
      }
      entries.set(key,value);
    }
    const result = Object.create(null);
    for (const key of Array.from(entries.keys()).sort()) result[key] = entries.get(key);
    return result;
  }
  function readEnvFile(path) {
    if (typeof path === "number")
      throw argumentTypeError("path","string or an instance of Buffer or URL",path);
    return parseEnv(readFileSync(path,"utf8"));
  }
  function applyEnv(entries) {
    for (const key of Object.keys(entries)) {
      if (!Object.hasOwn(processEnv,key)) processEnv[key] = entries[key];
    }
  }
  if (handle._ctx.standalone) {
    proc.loadEnvFile = function loadEnvFile(path = ".env") {
      applyEnv(readEnvFile(path ?? ".env"));
    };
    handle._ctx.readEnvFile = readEnvFile;
    handle._ctx.applyStartupEnv = entries => { applyEnv(entries); configureDebug(); };
  }
  const utilMod = {
    callbackify, aborted, parseEnv,
    getSystemErrorName, debuglog, debug:debuglog,
    getCallSites,
    format: utilFormat, formatWithOptions, inspect: utilInspect, promisify, deprecate,
    stripVTControlCharacters, styleText, parseArgs, isDeepStrictEqual, inherits,
    TextEncoder: globalThis.TextEncoder, TextDecoder: globalThis.TextDecoder,
    types: {
      isNativeError: (value) => host.isNativeError(value),
      // @ref LLP 0019.003#3-built-in-identity-and-discovery — the original
      // environment record uses an internal proxy for string coercion.
      isProxy: value => value !== processEnv && !moduleNamespaces.has(value) && host.isProxy(value) &&
        (handle._ctx.contextReference?.(value)?.proxy ?? true),
      isModuleNamespaceObject: value => moduleNamespaces.has(value),
      isKeyObject: handle._ctx.isKeyObject ?? (() => false),
      isCryptoKey(value) {
        if (!cryptoType || !value || typeof value !== "object") return false;
        try { cryptoType.call(value); return true; } catch { return false; }
      },
      // @ref LLP 0019.003#3-built-in-identity-and-discovery — InspectContainer
      // reads the internal kind even if the prototype or tag has changed.
      isMap: value => collectionKind(value) === 1,
      isSet: value => collectionKind(value) === 2,
      isMapIterator: value => { const k=collectionKind(value); return k===3 || k===4; },
      isSetIterator: value => { const k=collectionKind(value); return k===5 || k===6; },
      isWeakMap: value => collectionKind(value) === 7,
      isWeakSet: value => collectionKind(value) === 8,
      isArrayBufferView: ArrayBuffer.isView,
      isTypedArray: x => viewType.call(x) !== undefined,
      isDataView: x => ArrayBuffer.isView(x) && viewType.call(x) === undefined,
      isAnyArrayBuffer: x => isArrayBufferInstance(x) || isSharedArrayBufferInstance(x),
      isSharedArrayBuffer: x => isSharedArrayBufferInstance(x),
      isDate: (x) => x instanceof Date,
      isRegExp: (x) => x instanceof RegExp,
      isPromise,
      isArrayBuffer: (x) => isArrayBufferInstance(x),
    },
  };

  for (const kind of ["Int8Array","Uint8Array","Uint8ClampedArray","Int16Array","Uint16Array",
                      "Int32Array","Uint32Array","Float16Array","Float32Array","Float64Array",
                      "BigInt64Array","BigUint64Array"]) {
    utilMod.types["is" + kind] = x => viewType.call(x) === kind;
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

  // @ref LLP 0019.003#47-node-and-web-streams — leave unread chunks in
  // the source queue. Only a pending next() can take a chunk out of it.
  const {Readable} = modules["node:stream"];
  function destroyStream(s, err) {
    if (!s || s.destroyed) return;
    if (!err && !s.readableEnded && !s.writableFinished) err = abortError();
    if (typeof s.destroy === "function") {
      s._detachUpload?.();
      s.destroy(err);
    }
    else if (typeof s.close === "function") s.close();
    else if (typeof s.emit === "function") proc.nextTick(() => {
      if (err) s.emit("error",err);
      s.emit("close");
    });
  }
  // @ref LLP 0019.003#47-node-and-web-streams — translate legacy data
  // events into queued chunks. Only restart a producer we paused.
  function wrap(source) {
    let blocked = false;
    const close = () => this.destroy();
    const listeners = {
      data:value => {
        if (!this.push(value) && !blocked && source.pause) {
          blocked = true;
          source.pause();
        }
      },
      end:() => this.push(null),
      error:err => this._readFailure(err),
      close, destroy:close,
    };
    this._read = () => {
      if (!blocked) return;
      blocked = false;
      source.resume?.();
    };
    for (const name of Object.keys(listeners)) source.on(name,listeners[name]);
    this.once("close",() => {
      for (const name of Object.keys(listeners)) source.removeListener?.(name,listeners[name]);
    });
    for (const key of Object.keys(source)) {
      if (!(key in this) && typeof source[key] === "function") this[key] = source[key].bind(source);
    }
    return this;
  }
  Object.defineProperty(Readable.prototype,"wrap",{value:wrap,writable:true,configurable:true});
  Readable.wrap = (source,opts) => new Readable({
    objectMode:source.readableObjectMode ?? source.objectMode ?? true,...opts,
    destroy(err,done) {
      source.destroy ? source.destroy(err) : source.close?.();
      done(err);
    },
  }).wrap(source);
  function iterator(opts) {
    if (opts !== undefined && (!opts || typeof opts !== "object"))
      throw argumentTypeError("options","object",opts);
    let stream = this;
    const waiting = [];
    let stop, done = false, error, pulling = false;
    function wake() {
      if (pulling) return;
      pulling = true;
      while (waiting.length) {
        if (done) {
          const request = waiting.shift();
          if (error) { request.reject(error); error = null; }
          else request.resolve({value:undefined,done:true});
          continue;
        }
        // Destruction stops new reads immediately. Wait for finished()
        // to report the destroy hook's outcome, even with queued input.
        if (stream.destroyed) break;
        const value = stream.read();
        if (value === null) break;
        // Yield one result per promise turn. An async generator awaits
        // the value before servicing the next queued next() request.
        const request = waiting.shift();
        Promise.resolve(value).then(item => {
          request.resolve({value:item,done:false});
          pulling = false;
          wake();
        },err => {
          request.reject(err);
          pulling = false;
          close();
        });
        return;
      }
      pulling = false;
    }
    function finish(err) {
      stream.removeListener("readable",wake);
      if (!done) { done = true; error = err; }
      wake();
    }
    function close() {
      if (done || !stop) { done = true; return; }
      done = true;
      stream.removeListener("readable",wake);
      if (opts?.destroyOnReturn === false || stream.readableEnded) stop();
      else destroyStream(stream);
      wake();
    }
    return {
      get stream() { return stream; },
      [Symbol.asyncIterator]() { return this; },
      next() {
        if (!stop && !done) {
          if (typeof stream.read !== "function") stream = Readable.wrap(stream);
          stop = finished(stream,{writable:false,cleanup:true},finish);
          if (stream.readableFlowing === null) stream.readableFlowing = false;
          stream.on("readable",wake);
        }
        return new Promise((resolve,reject) => {
          waiting.push({resolve,reject});
          wake();
        });
      },
      async return(value) { close(); return {value,done:true}; },
      async throw(err) { close(); throw err; },
    };
  }
  Object.defineProperty(Readable.prototype,"iterator",{value:iterator,writable:true,configurable:true});
  Object.defineProperty(Readable.prototype,Symbol.asyncIterator,{
    value() { return iterator.call(this); }, writable:true,configurable:true,
  });
  Readable.from = function (iterable, opts) {
    if (typeof iterable === "string" || Buffer.isBuffer(iterable))
      return new Readable({objectMode:true,...opts,read() { this.push(iterable); this.push(null); }});
    const asyncMethod = iterable?.[Symbol.asyncIterator];
    const method = asyncMethod ?? iterable?.[Symbol.iterator];
    if (typeof method !== "function") throw argumentTypeError("iterable","Iterable",iterable);
    const it = method.call(iterable);
    let exhausted = false, pulling = false;
    async function release(err) {
      if (err && typeof it.throw === "function") {
        const result = await it.throw(err);
        await result.value;
        if (result.done) return;
      }
      if (typeof it.return === "function") await (await it.return()).value;
    }
    return new Readable({
      objectMode:true,highWaterMark:1,...opts,
      async read() {
        if (pulling) return;
        pulling = true;
        try {
          // @ref LLP 0019.003#47-node-and-web-streams — synchronous
          // iterators can fill the current read before it returns.
          while (!this.destroyed) {
            const step = asyncMethod ? await it.next() : it.next();
            if (step.done) { exhausted = true; this.push(null); break; }
            let value = step.value;
            if (!asyncMethod && typeof value?.then === "function") value = await value;
            if (value === null) throw streamError(TypeError,"ERR_STREAM_NULL_VALUES","May not write null values to stream");
            if (this.destroyed || !this.push(value)) break;
          }
        } catch (err) { this.destroy(err); }
        finally { pulling = false; }
      },
      destroy(err,done) {
        if (exhausted) done(err);
        else release(err).then(() => done(err),done);
      }
    });
  };

  // --- node:stream/promises & node:stream/web ---
  function streamError(Type,code,message) {
    const e = new Type(message);
    e.code = code;
    Object.defineProperty(e,"toString",{value() { return this.name + " [" + this.code + "]: " + this.message; }});
    return e;
  }
  function prematureClose() {
    return streamError(Error,"ERR_STREAM_PREMATURE_CLOSE","Premature close");
  }
  function checkSignal(signal) {
    if (signal !== undefined && typeof signal?.aborted !== "boolean")
      throw argumentTypeError("options.signal","AbortSignal",signal);
  }
  function abortError(signal) {
    return Object.assign(new Error("The operation was aborted"),{name:"AbortError",code:"ABORT_ERR",cause:signal?.reason});
  }
  function finished(stream, opts, cb) {
    if (typeof opts === "function") { cb = opts; opts = {}; }
    if (typeof cb !== "function") throw argumentTypeError("callback","function",cb);
    if (opts != null && typeof opts !== "object") throw argumentTypeError("options","object",opts);
    checkSignal(opts?.signal);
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
      const abort = () => settle(abortError(opts.signal));
      if (opts?.signal?.aborted) proc.nextTick(abort);
      else opts?.signal?.addEventListener("abort",abort,{once:true});
      const unsubscribe = web.observe(stream,err => proc.nextTick(settle,err));
      return cancel;
    }
    if (typeof stream?.on !== "function" || typeof stream?.removeListener !== "function")
      throw argumentTypeError("stream","Stream",stream);
    const {Readable, Writable} = modules["node:stream"];
    let reading = opts?.readable ?? (stream instanceof Readable);
    let writing = opts?.writable ?? (stream instanceof Writable);
    if (stream.readableEnded || stream._ended) reading = false;
    if (stream.writableFinished) writing = false;
    const awaitClose = stream._emitClose && (stream.autoClose || stream._waitForClose ||
      (reading && stream.autoClose !== false && stream._readAutoDestroy &&
       (!(stream instanceof Writable) || writing || stream.writableFinished)));
    let called = false;
    function cleanup() {
      called = true;
      stream.removeListener("error",fail);
      stream.removeListener("end",end);
      stream.removeListener("finish",finish);
      stream.removeListener("close",close);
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
      if (awaitClose && !stream.closed) return;
      done();
    };
    const end = () => {
      reading = false;
      if (!(stream instanceof Writable) && !stream.writable) writing = false;
      check();
    };
    const finish = () => { writing = false; check(); };
    const close = () => {
      if (reading && stream._eof && !stream.destroyed && !stream.errored) return;
      if (stream.errored) done(stream.errored);
      else if (reading || writing) done(prematureClose());
      else done();
    };
    const fail = err => done(err);
    const abort = () => done(abortError(opts.signal));
    stream.on("end", end).on("finish", finish).on("close", close);
    if (opts?.error !== false) stream.on("error", fail);
    if (opts?.signal?.aborted) proc.nextTick(abort);
    else opts?.signal?.addEventListener("abort", abort, {once:true});
    if (stream.closed) proc.nextTick(close);
    else if (!reading && !writing) proc.nextTick(check);
    return cleanup;
  }
  function finishedPromise(stream, opts) {
    if (opts?.cleanup !== undefined && typeof opts.cleanup !== "boolean")
      throw argumentTypeError("cleanup","boolean",opts.cleanup);
    return new Promise((resolve, reject) => finished(stream, opts, err => err ? reject(err) : resolve()));
  }
  function pipeStreams(streams, cb, opts) {
    if (typeof cb !== "function") throw argumentTypeError("streams[stream.length - 1]","function",cb);
    if (streams.length === 1 && Array.isArray(streams[0])) streams = streams[0].slice();
    if (streams.length < 2)
      throw streamError(TypeError,"ERR_MISSING_ARGS",'The "streams" argument must be specified');
    const signal = opts?.signal;
    checkSignal(signal);
    const graph = handle._ctx.preparePipeline?.(streams,opts);
    if (!streams[0]?.pipe) streams[0] = Readable.from(streams[0]);
    const last = streams.length - 1, output = streams[last];
    const leaveOpen = opts?.end === false && !graph?.ownsOutput;
    const cleanups = [];
    let remaining = streams.length, error, scheduled = false;
    // @ref LLP 0019.003#47-node-and-web-streams — the pipeline owns one
    // abort listener. Keep observing each stage while destroy hooks run.
    function fail(err) {
      if (error) {
        if (error.code === "ERR_STREAM_PREMATURE_CLOSE" && err.code !== "ABORT_ERR") error = err;
        return;
      }
      error = err;
      graph?.abort(err);
      for (const s of streams) destroyStream(s,err);
    }
    function abort() { fail(abortError(signal)); }
    function complete(err) {
      if (err) fail(err);
      if (--remaining || scheduled) return;
      scheduled = true;
      proc.nextTick(() => {
        signal?.removeEventListener("abort",abort);
        for (const remove of cleanups) remove();
        if (graph && !error) for (const i of graph.consumes) {
          const input = streams[i-1];
          if (!input.readableEnded && !input.destroyed) destroyStream(input);
        }
        graph?.abort(error);
        cb(error,graph?.value);
      });
    }
    for (let i = 0; i <= last; i++) {
      const s = streams[i];
      if (!s || typeof s.on !== "function" || (i && !graph?.consumes.has(i) && typeof s.write !== "function"))
        throw argumentTypeError("streams[" + i + "]","Stream",s);
    }
    streams.forEach((s,i) => {
      const writing = i > 0 && (i === last || !graph?.consumes.has(i));
      if (i === last && leaveOpen) {
        // There will be no finish event. The upstream end releases this
        // pipe, leaving in-flight writes in the caller's original queue.
        const early = () => { if (!streams[i-1].readableEnded) fail(prematureClose()); };
        s.on("error",fail).on("close",early).on("finish",early);
        cleanups.push(() => s.off("error",fail).off("close",early).off("finish",early));
        remaining--;
        return;
      }
      // A function stage drives its own input and may return early. Its
      // result decides whether iterator cancellation represents an error.
      const consumed = graph?.consumes.has(i+1);
      const remove = finished(s,{readable:i < last && !consumed,writable:writing},
        err => complete(consumed && err?.code === "ABORT_ERR" ? undefined : err));
      if (i === last && s instanceof Readable) cleanups.push(remove);
    });
    if (signal?.aborted) {
      proc.nextTick(abort);
      return graph?.destination ?? output;
    }
    signal?.addEventListener("abort",abort,{once:true});
    for (let i = 0; i < last; i++) {
      if (graph?.consumes.has(i+1)) continue;
      const source = streams[i], sink = streams[i+1];
      if (sink.destroyed || sink.closed || sink.writableFinished) {
        fail(streamError(Error,"ERR_STREAM_UNABLE_TO_PIPE","Cannot pipe to a closed or destroyed stream"));
        break;
      }
      const end = i + 1 !== last || !leaveOpen;
      if (end) {
        const early = () => {
          if (source.readableEnded === false && !source._ended) fail(prematureClose());
        };
        sink.once("finish",early);
        cleanups.push(() => sink.off("finish",early));
        // Standard output stays open under plain pipe(). A pipeline
        // owns the finish signal for these destinations.
        if (sink === proc.stdout || sink === proc.stderr) {
          if (source.readableEnded) proc.nextTick(() => sink.end());
          else source.once("end", () => sink.end());
        }
      }
      source.pipe(sink,{end});
    }
    return graph?.destination ?? output;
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
  Object.defineProperty(pipelinePromise,"name",{value:"pipeline",configurable:true});
  Object.defineProperty(finishedPromise,"name",{value:"finished",configurable:true});
  Object.defineProperty(pipeline,promisify.custom,{value:pipelinePromise,configurable:true});
  Object.defineProperty(finished,promisify.custom,{value:finishedPromise,configurable:true});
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

  // @ref LLP 0019.003#47-node-and-web-streams — retain incomplete bytes across writes.
  const decoderState = Symbol("StringDecoder");
  function StringDecoder(enc) {
    if (enc != null && enc !== "" && !Buffer.isEncoding(String(enc))) {
      const name = typeof enc === "string" ? enc : utilInspect(enc);
      throw Object.assign(new TypeError("Unknown encoding: " + name), {code:"ERR_UNKNOWN_ENCODING"});
    }
    this.encoding = normEnc(enc);
    this[decoderState] = {bytes:Buffer.alloc(4), need:0, total:0};
  }
  for (const [name,key] of [["lastChar","bytes"],["lastNeed","need"],["lastTotal","total"]]) {
    Object.defineProperty(StringDecoder.prototype, name, {
      enumerable:true, configurable:true, get() { return this[decoderState][key]; },
    });
  }
  function decoderTail(state, bytes, length, total) {
    state.bytes.set(bytes.subarray(bytes.length - length), 0);
    state.total = total;
    state.need = total - length;
    return bytes.length - length;
  }
  function completeBytes(state, bytes, enc) {
    const n = bytes.length;
    if (enc === "utf8") {
      // Check the shape of the last sequence only. The UTF-8 decoder
      // handles malformed sequences, including an overlong prefix at EOF.
      for (let i = n - 1; i >= 0 && i >= n - 3; i--) {
        const b = bytes[i];
        if ((b & 0xc0) === 0x80) continue;
        if (b < 0xc0 || b >= 0xf8) break;
        const total = b < 0xe0 ? 2 : b < 0xf0 ? 3 : 4;
        if (total > n - i) return decoderTail(state, bytes, n - i, total);
        break;
      }
    } else if (enc === "utf16le") {
      if (n % 2) return decoderTail(state, bytes, 1, 2);
      if ((bytes[n - 1] & 0xfc) === 0xd8) return decoderTail(state, bytes, 2, 4);
    } else if ((enc === "base64" || enc === "base64url") && n % 3) {
      return decoderTail(state, bytes, n % 3, 3);
    }
    return n;
  }
  StringDecoder.prototype.write = function write(buf) {
    const state = this?.[decoderState];
    if (!state) throw Object.assign(new TypeError("Value of this must be of type StringDecoder"),
      {code:"ERR_INVALID_THIS"});
    if (typeof buf === "string") return buf;
    if (!ArrayBuffer.isView(buf)) throw Object.assign(new TypeError(
      'The "buf" argument must be an instance of Buffer, TypedArray, or DataView. Received ' + utilInspect(buf)),
      {code:"ERR_INVALID_ARG_TYPE"});
    let bytes = Buffer.isBuffer(buf) ? buf : Buffer.from(buf.buffer, buf.byteOffset, buf.byteLength);
    let prefix = "";
    const enc = this.encoding;
    if (state.need) {
      let used = 0;
      while (state.need && used < bytes.length) {
        if (enc === "utf8" && (bytes[used] & 0xc0) !== 0x80) break;
        state.bytes[state.total - state.need] = bytes[used++];
        state.need--;
      }
      if (state.need && used === bytes.length) return "";
      prefix = state.bytes.toString(enc, 0, state.total - state.need);
      state.total = state.need = 0;
      bytes = bytes.subarray(used);
    }
    return prefix + bytes.toString(enc, 0, completeBytes(state, bytes, enc));
  };
  StringDecoder.prototype.end = function end(buf) {
    const text = buf === undefined ? "" : this.write(buf);
    const state = this[decoderState];
    if (!state.need) return text;
    const length = state.total - state.need;
    state.total = state.need = 0;
    return text + state.bytes.toString(this.encoding, 0, length);
  };
  StringDecoder.prototype.text = function text(buf, offset) {
    const state = this[decoderState];
    state.total = state.need = 0;
    return this.write(buf.subarray(offset));
  };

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
  class Histogram {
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
  class RecordableHistogram extends Histogram {
    record(value) {
      if (typeof value === "bigint") value = Number(value);
      if (typeof value !== "number")
        throw Object.assign(new TypeError("Value must be a number or bigint"), {code:"ERR_INVALID_ARG_TYPE"});
      if (!Number.isSafeInteger(value) || value < 1) histogramRange("val");
      this._record(value,1);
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
  }
  // @ref LLP 0019.003#49-performance-timeline — measure the elapsed time
  // between turns. Neither the loop nor a discarded monitor should stay alive.
  const {setInterval: startSample, clearInterval: stopSample} = modules["node:timers"];
  function sampleDelay(ref) {
    const monitor = ref.deref();
    if (!monitor) return stopSample(this);
    const now = host.hrTimeNs();
    if (monitor._last !== undefined) monitor._record(Math.max(1, Math.floor(now - monitor._last)),1);
    monitor._last = now;
  }
  class ELDHistogram extends Histogram {
    constructor(resolution) {
      super();
      this._resolution = resolution;
    }
    enable() {
      if (this._timer) return false;
      this._last = undefined;
      this._timer = startSample(sampleDelay,this._resolution,new WeakRef(this)).unref();
      return true;
    }
    disable() {
      if (!this._timer) return false;
      stopSample(this._timer);
      this._timer = undefined;
      return true;
    }
    [Symbol.dispose]() { this.disable(); }
  }
  function monitorEventLoopDelay(options = {}) {
    if (!options || typeof options !== "object" || Array.isArray(options))
      throw argumentTypeError("options","object",options);
    const {resolution = 10} = options;
    if (typeof resolution !== "number") throw argumentTypeError("options.resolution","number",resolution);
    if (!Number.isSafeInteger(resolution) || resolution < 1) histogramRange("options.resolution");
    return new ELDHistogram(resolution);
  }
  const perfHooks = { monitorEventLoopDelay, createHistogram: options => new RecordableHistogram(options), performance: globalThis.performance, Performance: globalThis.Performance };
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
  Object.assign(modules["node:readline"], { cursorTo, moveCursor, clearLine, clearScreenDown });
  modules["node:perf_hooks"] = perfHooks;
  modules["node:stream/web"] = streamWeb;
  modules["node:stream"].destroy = destroyStream;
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
    if (typeof id !== "string") throw argumentTypeError("id","string",id);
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
  // @ref LLP 0019.003#6-source-loader — internal lookups never warn.
  const parents = handle._ctx.moduleParents = new WeakMap();
  const warnParent = deprecate(() => {}, "module.parent is deprecated due to accuracy issues. " +
    "Please use require.main to find program entry point instead.", "DEP0144");
  function Module(id = "", parent) {
    this.id = id;
    this.path = pathDirname(id);
    this.exports = {};
    this.filename = null;
    this.loaded = false;
    this.children = [];
    parents.set(this,parent);
    if (parent && parent.children) parent.children.push(this);
  }
  Object.defineProperty(Module.prototype,"parent",{
    get() { if (handle._ctx.pendingDeprecation) warnParent(); return parents.get(this); },
    set(value) { if (handle._ctx.pendingDeprecation) warnParent(); parents.set(this,value); },
  });
  Module.prototype.require = function(spec) {
    return Module.createRequire(this.filename || pathResolve(this.id))(spec);
  };
  // @ref LLP 0019.003#6-source-loader — npm's promzard seeds a template
  // module's lookup paths. Computing the list needs no loader or file access.
  function nodeModulePaths(dir) {
    const paths = [];
    for (;;) {
      if (!dir.endsWith("/node_modules")) paths.push(pathResolve(dir, "node_modules"));
      const up = pathDirname(dir);
      if (up === dir) return paths;
      dir = up;
    }
  }
  // @ref LLP 0019.003#6-source-loader — a closed graph can locate adjacent
  // files without gaining a runtime source loader. Pin the entry before user
  // code can change cwd or process.argv, including on snapshot restore.
  const entryPath = () => proc.argv[1] ? pathResolve(proc.argv[1]) : "/$ibex/entry";
  let bundleEntry = entryPath();
  const pending = [];
  handle._ctx.refreshBundlePaths = () => {
    bundleEntry = entryPath();
    for (const bind of pending) bind();
    pending.length = 0;
  };
  Object.defineProperty(globalThis, "__ibex_bundle_location", {
    value(relative, record) {
      const target = record || Object.create(null);
      let url;
      function bind() {
        const filename = relative ? pathResolve(pathDirname(bundleEntry), relative) : bundleEntry;
        const dirname = pathDirname(filename);
        if (record) {
          Object.assign(record, { filename, path:dirname, id:relative ? filename : "." });
        } else {
          url = handle._ctx.pathToFileURL(filename).href;
          Object.assign(target, { dirname, filename, main:!relative && !globalThis.__ibex_snapshotting, url });
        }
      }
      bind();
      if (globalThis.__ibex_snapshotting) pending.push(bind);
      if (record) {
        // @ref LLP 0019.003#6-source-loader — packages call module.require
        // through aliases. Keep the compiler's live record and inherit the
        // closed host's Module methods, including in restored snapshots.
        Object.setPrototypeOf(record, Module.prototype);
        record.loaded = false;
      } else {
        target.resolve = function resolve(specifier) {
          const spec = String(specifier);
          if (spec.startsWith("node:")) return spec;
          if (isBuiltin(spec)) return "node:" + spec;
          if (/^[a-z][a-z\d+.-]*:/i.test(spec) || /^\.{0,2}\//.test(spec))
            return new URL(spec, url).href;
          throw Object.assign(new Error("Cannot resolve package '" + spec + "' in a closed bundle"),
            {code:"ERR_MODULE_NOT_FOUND"});
        };
      }
      return target;
    }
  });

  Module._nodeModulePaths = dir => {
    if (typeof dir !== "string") throw argumentTypeError("paths[0]", "string", dir);
    return nodeModulePaths(pathResolve(dir));
  };
  Object.assign(Module, { Module, createRequire, isBuiltin, syncBuiltinESMExports:handle._ctx.syncBuiltinESMExports });
  if (handle._ctx.standalone) Module.findPackageJSON = handle._ctx.findPackageJSON;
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
