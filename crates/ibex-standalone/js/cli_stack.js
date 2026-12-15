// @ref LLP 0019.003#3-built-in-identity-and-discovery — collect immutable frame
// information at capture time and run the application's formatter on first read.
export function init(callSites) {
  if (Object.isFrozen(Error)) return;
  const define = Object.defineProperty;
  const apply = Reflect.apply;
  const errorString = Error.prototype.toString;
  const errorCtor = Error;
  let formatter = ErrorPrepareStackTrace;
  let limit = 10;
  let formatting = false;

  class CallSite {
    constructor(record) { this._frame = record; }
    getFileName() { return this._frame.scriptName || null; }
    getScriptNameOrSourceURL() { return this.getFileName(); }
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
      let loc = this.getFileName() || "<anonymous>";
      if (this.getLineNumber()) loc += ":" + this.getLineNumber();
      if (this.getColumnNumber()) loc += ":" + this.getColumnNumber();
      return name ? (this.isConstructor() ? "new " : "") + name + " (" + loc + ")" : loc;
    }
  }

  function ErrorPrepareStackTrace(error, sites) {
    let str = apply(errorString, error, []);
    // @ref LLP 0019.003#3-built-in-identity-and-discovery — leave generated
    // positions intact for application-provided formatters and their caches.
    const map = globalThis.__ibex_cli_handle?._ctx?.mapStackFrame;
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
    let frames = typeof limit === "number" ? callSites(limit, skip, true) : null;
    let cached;
    const descriptor = {
      configurable:true, enumerable:false,
      get() {
        if (!frames) return cached;
        const sites = frames.map(record => new CallSite(record));
        const wasFormatting = formatting;
        formatting = true;
        try {
          const prepare = !wasFormatting && typeof formatter === "function" ? formatter : ErrorPrepareStackTrace;
          cached = apply(prepare, errorCtor, [target, sites]);
          frames = null;
          if (typeof cached === "string")
            globalThis.__ibex_cli_handle?._ctx?.formattedStacks?.set(descriptor.get,cached);
          return cached;
        } finally { formatting = wasFormatting; }
      },
      set(value) {
        cached = value;
        frames = null;
        globalThis.__ibex_cli_handle?._ctx?.formattedStacks?.delete(descriptor.get);
      },
    };
    define(target,"stack",descriptor);
  }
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
  define(errorCtor, "captureStackTrace", {
    value:captureStackTrace, configurable:true, writable:true, enumerable:false,
  });
  return captureStackTrace;
}
