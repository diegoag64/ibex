// @ref LLP 0019.003#3-built-in-identity-and-discovery — collect immutable frame
// information at capture time and run the application's formatter on first read.
export function init(callSites, webcrypto, ...constructors) {
  // @ref LLP 0019.003#63-script-contexts — the script VM has its
  // own formatter and no CLI global or web error constructors.
  const inner = webcrypto === null;
  if (!inner) installQuotaError(webcrypto);
  function context() { return inner ? undefined : globalThis.__ibex_cli_handle?._ctx; }
  if (Object.isFrozen(Error)) return;
  const define = Object.defineProperty;
  const apply = Reflect.apply;
  const errorString = Error.prototype.toString;
  const errorCtor = Error;
  const source = inner ? errorCtor : constructors[0];
  const descriptorOf = Object.getOwnPropertyDescriptor;
  let formatter = ErrorPrepareStackTrace;
  let limit = 10;
  let formatting = false;

  class CallSite {
    constructor(record) { this._frame = record; }
    getFileName() { return this._frame.scriptName || null; }
    getScriptNameOrSourceURL() { return this._frame.sourceURL || this.getFileName(); }
    getFunctionName() { return this._frame.functionName || null; }
    getLineNumber() { return this._frame.lineNumber || null; }
    getColumnNumber() { return this._frame.columnNumber || null; }
    isConstructor() { return this._frame.construct; }
    isToplevel() { return this._frame.toplevel; }
    // Never retain live closures, receivers, or arguments in a stack trace.
    getThis() { return undefined; }
    getFunction() { return undefined; }
    getTypeName() { return null; }
    getMethodName() { return null; }
    isNative() { return false; }
    isEval() { return false; }
    getEvalOrigin() { return undefined; }
    isAsync() { return false; }
    isPromiseAll() { return false; }
    getPromiseIndex() { return null; }
    toString() {
      const name = this.getFunctionName();
      let loc = this.getScriptNameOrSourceURL() || "<anonymous>";
      if (this.getLineNumber()) loc += ":" + this.getLineNumber();
      if (this.getColumnNumber()) loc += ":" + this.getColumnNumber();
      return name ? (this.isConstructor() ? "new " : "") + name + " (" + loc + ")" : loc;
    }
  }

  function ErrorPrepareStackTrace(error, sites) {
    let str = apply(errorString, error, []);
    // @ref LLP 0019.003#3-built-in-identity-and-discovery — leave generated
    // positions intact for application-provided formatters and their caches.
    const map = context()?.mapStackFrame;
    for (const site of sites) {
      const frame = map?.(site._frame);
      str += "\n    at " + (frame ? new CallSite(frame) : site);
    }
    return str;
  }

  function captureStackTrace(target, constructorOpt) {
    if (!target || (typeof target !== "object" && typeof target !== "function"))
      throw new TypeError("invalid_argument");
    const skip = typeof constructorOpt === "function" ? constructorOpt : undefined;
    // Read only a data property at capture. A limit getter must not run
    // application code during native error construction.
    const depth = source ? descriptorOf(source,"stackTraceLimit")?.value : limit;
    let frames = typeof depth === "number" ? callSites(depth, skip, true) : null;
    let cached;
    const descriptor = {
      configurable:true, enumerable:false,
      get() {
        if (!frames) return cached;
        const sites = frames.map(record => new CallSite(record));
        const wasFormatting = formatting;
        formatting = true;
        try {
          const hook = !wasFormatting && (source ? source.prepareStackTrace : formatter);
          const prepare = typeof hook === "function" ? hook : ErrorPrepareStackTrace;
          cached = apply(prepare, source || errorCtor, [target, sites]);
          frames = null;
          if (typeof cached === "string")
            context()?.formattedStacks?.set(descriptor.get,cached);
          return cached;
        } finally { formatting = wasFormatting; }
      },
      set(value) {
        cached = value;
        frames = null;
        context()?.formattedStacks?.delete(descriptor.get);
      },
    };
    define(target,"stack",descriptor);
  }
  if (inner) {
    define(errorCtor, "stackTraceLimit", {
      configurable:true, writable:true, enumerable:true, value:limit,
    });
  } else {
    define(errorCtor, "stackTraceLimit", {
      configurable:true, get() { return limit; }, set(n) { limit = n; },
    });
    define(errorCtor, "prepareStackTrace", {
      configurable:true, get() { return formatter; }, set(fn) { formatter = fn; },
    });
    // @ref LLP 0019.003#3-built-in-identity-and-discovery — framework
    // formatters install this alongside prepareStackTrace. Keep the slot
    // private to this realm while leaving the prototype itself frozen.
    const custom = Symbol.for("nodejs.util.inspect.custom");
    const proto = errorCtor.prototype;
    let inspect;
    define(proto, custom, {
      configurable:true,
      get() { return inspect; },
      set(value) {
        if (this === proto) inspect = value;
        else define(this,custom,{value,writable:true,configurable:true,enumerable:true});
      }
    });
  }
  define(errorCtor, "captureStackTrace", {
    value:captureStackTrace, configurable:true, writable:true, enumerable:false,
  });
  if (constructors.length) installSourceErrors(constructors);
  return captureStackTrace;
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — source libraries
// attach static metadata to Error. Use the original prototypes so native
// exceptions and instances from user code have the same identity.
function installSourceErrors(constructors) {
  const base = constructors[0];
  const define = Object.defineProperty;
  for (const ctor of constructors) {
    const proto = globalThis[ctor.name].prototype;
    define(ctor,"prototype",{value:proto});
    if (ctor !== base) Object.setPrototypeOf(ctor,base);
    // A frozen prototype must still allow assignment on derived objects.
    define(proto,"constructor",{
      get() { return ctor; },
      set(value) {
        if (this === proto) throw new TypeError("Cannot assign to read only property 'constructor'");
        define(this,"constructor",{value,writable:true,configurable:true,enumerable:true});
      },
    });
  }
  for (const key of ["captureStackTrace","isError","stackTraceLimit","prepareStackTrace"]) {
    define(base,key,{value:Error[key],writable:true,configurable:true,enumerable:key === "stackTraceLimit"});
  }
}

// @ref LLP 0019.003#32-binary-data — specialize the Web Crypto quota
// exception before lockdown. A DOMException with the same name stays plain.
function installQuotaError(webcrypto) {
  const details = new WeakMap();
  function read(options, key) {
    if (options == null || !(key in options)) return null;
    const n = +options[key];
    if (!Number.isFinite(n)) throw new TypeError("options." + key + " must be finite");
    if (n < 0) throw new RangeError("options." + key + " must not be negative");
    return n;
  }
  class QuotaExceededError extends DOMException {
    constructor(message = "", options) {
      super(message, "QuotaExceededError");
      const quota = read(options, "quota"), requested = read(options, "requested");
      if (quota !== null && requested !== null && requested < quota)
        throw new RangeError("options.requested must not be less than options.quota");
      details.set(this, {quota, requested});
    }
    get [Symbol.toStringTag]() { return "QuotaExceededError"; }
  }
  for (const key of ["quota", "requested"]) {
    Object.defineProperty(QuotaExceededError.prototype, key, {
      configurable:true, enumerable:true,
      get() {
        const data = details.get(this);
        if (!data) throw Object.assign(new TypeError("Invalid QuotaExceededError receiver"), {code:"ERR_INVALID_THIS"});
        return data[key];
      }
    });
  }
  Object.defineProperty(globalThis, "QuotaExceededError", {value:QuotaExceededError, writable:true, configurable:true});
  if (typeof Crypto !== "function") return;
  const provider = globalThis.crypto, original = Crypto.prototype.getRandomValues;
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — only this VM's
  // public receiver delegates to the private, branded Web Crypto object.
  if (webcrypto) {
    const proto = Crypto.prototype;
    const uuid = proto.randomUUID, subtle = Object.getOwnPropertyDescriptor(proto,"subtle").get;
    const methods = {
      randomUUID() { return uuid.call(this === webcrypto ? provider : this); },
      get subtle() { return subtle.call(this === webcrypto ? provider : this); },
    };
    Object.defineProperty(proto,"randomUUID",{value:methods.randomUUID});
    Object.defineProperty(proto,"subtle",{get:Object.getOwnPropertyDescriptor(methods,"subtle").get});
  }
  const methods = {
    getRandomValues(typedArray) {
      if (this !== provider && !(webcrypto && this === webcrypto))
        throw Object.assign(new TypeError('Value of "this" must be of type Crypto'), {code:"ERR_INVALID_THIS"});
      if (!arguments.length)
        throw Object.assign(new TypeError("Failed to execute 'getRandomValues' on 'Crypto': 1 argument required, but only 0 present."), {code:"ERR_MISSING_ARGS"});
      try { return original.call(provider, typedArray); }
      catch (err) {
        if (err instanceof DOMException && err.name === "QuotaExceededError")
          throw new QuotaExceededError("The requested length exceeds 65,536 bytes");
        throw err;
      }
    }
  };
  Object.defineProperty(Crypto.prototype, "getRandomValues", {value:methods.getRandomValues});
}
