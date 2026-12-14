// @ref LLP 0019.003#63-script-contexts — native source files alone install
// this module. Never evaluate a script by passing it to the host's eval.
export function init(host) {
  const ctx = globalThis.__ibex_cli_handle._ctx;
  const {serialize,deserialize} = ctx.modules["node:v8"];
  const contexts = new WeakMap();
  function fail(code,message,C = TypeError) { throw Object.assign(new C(message),{code}); }
  function options(value) {
    if (typeof value === "string") return {filename:value};
    if (value === undefined) return {};
    if (value === null || typeof value !== "object") fail("ERR_INVALID_ARG_TYPE","Expected an options object");
    return value;
  }
  function timeout(opts) {
    const n = opts.timeout;
    if (n === undefined) return 0;
    if (typeof n !== "number") fail("ERR_INVALID_ARG_TYPE","timeout must be a number");
    if (!Number.isInteger(n) || n < 1 || n > 4294967295)
      fail("ERR_OUT_OF_RANGE","Invalid timeout",RangeError);
    return n;
  }
  function name(opts) {
    if (opts.filename === undefined) return "evalmachine.<anonymous>";
    if (typeof opts.filename !== "string") fail("ERR_INVALID_ARG_TYPE","filename must be a string");
    return opts.filename;
  }
  function isContext(value) {
    if (!value || typeof value !== "object") fail("ERR_INVALID_ARG_TYPE","Expected a context object");
    return contexts.has(value);
  }
  function createContext(sandbox = {},opts = {}) {
    if (isContext(sandbox)) return sandbox;
    const {codeGeneration,microtaskMode} = options(opts);
    if (codeGeneration !== undefined) {
      if (!codeGeneration || typeof codeGeneration !== "object")
        fail("ERR_INVALID_ARG_TYPE","Expected codeGeneration options");
      for (const k of ["strings","wasm"])
        if (codeGeneration[k] !== undefined && typeof codeGeneration[k] !== "boolean")
          fail("ERR_INVALID_ARG_TYPE","Invalid codeGeneration setting");
    }
    if (microtaskMode !== undefined && microtaskMode !== "afterEvaluate")
      fail("ERR_INVALID_ARG_VALUE","Invalid microtaskMode");
    contexts.set(sandbox,{keys:[],functions:new Map(),ids:new WeakMap(),
      hosts:[],refs:new WeakMap(),strings:codeGeneration?.strings !== false});
    return sandbox;
  }

  // Retain the code in the creating context. Only a numeric reference
  // crosses to the parent, even for a function closing over local variables.
  function transfer(sandbox,bytes,ms,call) {
    const state = contexts.get(sandbox);
    if (!state) fail("ERR_INVALID_ARG_TYPE",!sandbox || typeof sandbox !== "object" ?
      'The "contextifiedObject" argument must be of type object' :
      'The "contextifiedObject" argument must be an vm.Context');
    function encode(v) {
      if (v === sandbox) return ["global"];
      if (state.ids.has(v)) return ["function",state.ids.get(v)];
      if (v === null || (typeof v !== "object" && typeof v !== "function") ||
          v instanceof Date || v instanceof RegExp || v instanceof ArrayBuffer || ArrayBuffer.isView(v))
        return ["value",v];
      if (!state.refs.has(v)) {
        state.refs.set(v,state.hosts.length);
        state.hosts.push(v);
      }
      return ["host",state.refs.get(v),Array.isArray(v) ? "array" : typeof v];
    }
    function decode([kind,value,name,length]) {
      if (kind === "global") return sandbox;
      if (kind === "value") return value;
      if (kind === "host") return state.hosts[value];
      if (!state.functions.has(value)) {
        const fn = function(...args) { return transfer(sandbox,undefined,0,[value,encode(this),args.map(encode)]); };
        Object.defineProperties(fn,{name:{value:name,configurable:true},length:{value:length,configurable:true}});
        state.functions.set(value,fn);
        state.ids.set(fn,value);
      }
      return state.functions.get(value);
    }
    function dispatch(data) {
      const [id,op,key,receiver,params] = deserialize(data);
      const target = state.hosts[id];
      try {
        let result;
        switch (op) {
          case "get": result = Reflect.get(target,key); break;
          case "has": result = Reflect.has(target,key); break;
          case "set": result = Reflect.set(target,key,decode(receiver)); break;
          case "delete": result = Reflect.deleteProperty(target,key); break;
          case "apply": result = Reflect.apply(target,decode(receiver),params.map(decode)); break;
          case "construct": result = Reflect.construct(target,params.map(decode)); break;
          case "keys": return serialize([false,["value",Object.keys(target)]]);
          default: throw new TypeError("Unknown context operation");
        }
        return serialize([false,encode(result)]);
      } catch (e) { return serialize([true,e,e?.code]); }
    }
    const values = Object.create(null);
    const keys = sandbox === globalThis ? Object.keys(sandbox) : Object.getOwnPropertyNames(sandbox);
    for (const key of keys) {
      const d = Object.getOwnPropertyDescriptor(sandbox,key);
      if (d) values[key] = [encode(sandbox[key]),d.enumerable,d.writable ?? !!d.set,d.configurable];
    }
    const removed = state.keys.filter(k => !Object.hasOwn(values,k));
    const input = serialize([values,removed,call]);
    const [result,thrown,globals,deleted,code] = deserialize(host(3,sandbox,bytes,input,ms,state.strings,dispatch));
    for (const key of deleted) delete sandbox[key];
    state.keys = Object.keys(globals);
    for (const key of state.keys) {
      const [entry,enumerable,writable,configurable] = globals[key];
      const value = decode(entry);
      const d = Object.getOwnPropertyDescriptor(sandbox,key);
      if (d && !("value" in d)) {
        if (d.set && !Object.is(sandbox[key],value)) sandbox[key] = value;
      } else if (!d || !Object.is(d.value,value) || d.enumerable !== enumerable ||
                 d.writable !== writable || d.configurable !== configurable) {
        Object.defineProperty(sandbox,key,{value,writable,configurable,enumerable});
      }
    }
    const value = decode(result);
    if (thrown) {
      if (code !== undefined && value instanceof Error) value.code = code;
      throw value;
    }
    return value;
  }

  class Script {
    #bytes;
    constructor(code,opts) {
      const o = options(opts);
      this.#bytes = host(1,String(code),name(o));
      if (o.cachedData !== undefined) this.cachedDataRejected = true;
    }
    runInThisContext(opts) {
      return host(2,this.#bytes,timeout(options(opts)));
    }
    runInContext(sandbox,opts) {
      return transfer(sandbox,this.#bytes,timeout(options(opts)));
    }
    runInNewContext(sandbox,opts) {
      if (typeof this?.runInContext !== "function") throw new TypeError("this.runInContext is not a function");
      return this.runInContext(createContext(sandbox,options(opts)),opts);
    }
  }
  function createScript(code,opts) { return new Script(code,opts); }
  function runInContext(code,sandbox,opts) { return new Script(code,opts).runInContext(sandbox,opts); }
  function runInNewContext(code,sandbox,opts) { return new Script(code,opts).runInNewContext(sandbox,opts); }
  function runInThisContext(code,opts) { return new Script(code,opts).runInThisContext(opts); }
  function compileFunction(code,params = [],opts) {
    if (typeof code !== "string" || !Array.isArray(params) || params.some(p => typeof p !== "string"))
      fail("ERR_INVALID_ARG_TYPE","Expected a string body and a list of parameter names");
    const o = options(opts);
    if (o.contextExtensions?.length) fail("ERR_NOT_IMPLEMENTED","Unsupported context extensions",Error);
    const bytes = host(4,params.join(","),code,name(o));
    return o.parsingContext === undefined ? host(2,bytes,0) : transfer(o.parsingContext,bytes,0);
  }
  const api = {Script,createScript,createContext,isContext,runInContext,runInNewContext,runInThisContext,compileFunction};
  const Module = ctx.modules["node:module"];
  // Copy descriptors without opening optional modules or issuing the
  // lazy sys deprecation warning when the process starts.
  const modules = Object.create(Object.getPrototypeOf(ctx.modules),Object.getOwnPropertyDescriptors(ctx.modules));
  modules["node:vm"] = api;
  ctx.modules = globalThis.__ibex_node_modules = Object.freeze(modules);
  Module.builtinModules = Object.freeze([...Module.builtinModules,"vm"].sort());
}
