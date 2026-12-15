// @ref LLP 0019.003#62-webassembly — interpret binary modules only in hosts with Wasm enabled.
export function init(host, compile) {
  class CompileError extends Error {}
  class LinkError extends Error {}
  class RuntimeError extends Error {}
  for (const type of [CompileError, LinkError, RuntimeError]) {
    Object.defineProperty(type.prototype, "name", {value:type.name, writable:true, configurable:true});
  }
  function bytes(value) {
    if (value instanceof ArrayBuffer) return new Uint8Array(value);
    if (ArrayBuffer.isView(value)) return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    throw new TypeError("Expected WebAssembly bytes");
  }
  const modules = new WeakMap();
  function info(module) {
    const data = modules.get(module);
    if (!data) throw new TypeError("Expected a WebAssembly.Module");
    return data;
  }
  class Module {
    constructor(value) {
      const src = bytes(value);
      if (!compile) throw new CompileError("Wasm code generation disallowed by embedder");
      let fields;
      try { fields = host(1, this, src); }
      catch (e) { throw new CompileError(e.message); }
      register(this,fields);
    }
    static imports(module) { return info(module).imports.map(({module,name,kind}) => ({module,name,kind})); }
    static exports(module) { return info(module).exports.map(({name, kind}) => ({name, kind})); }
  }
  function register(owner,fields) {
    const imports = [], exports = [];
    for (let i = 0; i < fields.length; i += 4) {
      const kind = fields[i], name = fields[i+1], index = fields[i+2], sig = fields[i+3];
      if (kind === "import") {
        const [type,result] = sig.split(":");
        imports.push({module:name, name:index, kind:type, result});
      }
      else exports.push({name, kind, index, sig});
    }
    modules.set(owner, {imports, exports});
    return owner;
  }

  const token = {};
  const memory = new WeakMap();
  const tables = new WeakMap();
  const globals = new WeakMap();
  const instances = new WeakMap();
  function scalar(type, value) {
    if (type === "l") return BigInt.asIntN(64, value);
    if (type === "i") return value | 0;
    return +value;
  }
  class Memory {
    constructor(key, state) {
      if (key !== token) throw new TypeError("Only exported WebAssembly memory is supported");
      memory.set(this, state);
    }
    get buffer() {
      const state = memory.get(this);
      if (!state.buffer || state.buffer.detached) state.buffer = host(4, state);
      return state.buffer;
    }
    grow(delta) {
      const n = Math.trunc(+delta);
      if (!(n >= 0 && n <= 4294967295)) throw new TypeError("Invalid page count");
      const state = memory.get(this);
      try { return host(5, state, n, state.buffer); }
      catch (e) { throw new RangeError(e.message); }
      finally { if (state.buffer?.detached) state.buffer = undefined; }
    }
  }
  class Table {
    constructor(key,state,name) {
      if (key !== token) throw new TypeError("Only exported WebAssembly tables are supported");
      tables.set(this,{state,name});
    }
    get length() {
      const {state,name} = tables.get(this);
      return host(9,state,name);
    }
    grow(delta,value = null) {
      const {state,name} = tables.get(this);
      const count = Math.trunc(+delta);
      if (!(count >= 0 && count <= 4294967295) || value !== null)
        throw new TypeError("Expected a table growth count and null initializer");
      try { return host(9,state,name,count); }
      catch (e) { throw new RangeError(e.message); }
    }
  }
  class Global {
    constructor(key, state, spec) {
      if (key !== token) throw new TypeError("Only exported WebAssembly globals are supported");
      globals.set(this, {state, spec});
    }
    get value() {
      const {state, spec} = globals.get(this);
      return host(6, state, spec.name);
    }
    set value(v) {
      const {state, spec} = globals.get(this);
      if (spec.sig[1] !== "+") throw new TypeError("Immutable WebAssembly global");
      host(6, state, spec.name, scalar(spec.sig[0], v));
    }
    valueOf() { return this.value; }
  }

  // @ref LLP 0019.003#62-webassembly — let the interpreter suspend before
  // invoking JS. No borrow of its store crosses the callback or coercion.
  const apply = Reflect.apply;
  function invoke(binding,params) {
    const value = apply(binding.func,undefined,params);
    if (binding.result) {
      const converted = scalar(binding.result,value);
      return binding.result === "f" ? Math.fround(converted) : converted;
    }
  }
  function step(op,state,name,...params) {
    try { return host(op,state,name,state.buffer,...params); }
    catch (e) { throw new RuntimeError(e.message); }
    finally { if (state.buffer?.detached) state.buffer = undefined; }
  }
  function exported(state, spec) {
    if (spec.kind === "memory") return new Memory(token, state);
    if (spec.kind === "table") return new Table(token,state,spec.name);
    if (spec.kind === "global") return new Global(token, state, spec);
    const fn = (...args) => {
      const params = [];
      for (let i = 0; i < spec.sig.length; i++) {
        const value = scalar(spec.sig[i],args[i]);
        params.push(spec.sig[i] === "f" ? Math.fround(value) : value);
      }
      // All supported imports are functions and precede locally defined
      // functions in the Wasm index space. A direct re-export has no frame.
      if (+spec.index < state.bindings.length) return invoke(state.bindings[spec.index],params);
      let out = step(3,state,spec.name,...params);
      while (Array.isArray(out)) {
        let result;
        try { result = invoke(state.bindings[out[0]],out.slice(1)); }
        catch (err) { host(8,state); throw err; }
        out = step(7,state,undefined,result);
      }
      return out;
    };
    Object.defineProperty(fn, "name", {value:spec.index, configurable:true});
    Object.defineProperty(fn, "length", {value:spec.sig.length, configurable:true});
    return fn;
  }
  class Instance {
    constructor(module, imports) {
      const meta = info(module);
      if (imports !== undefined && (imports === null || !["object","function"].includes(typeof imports))) {
        throw new TypeError("Expected an imports object");
      }
      const bindings = [];
      for (const spec of meta.imports) {
        if (imports === undefined) throw new TypeError("Missing WebAssembly imports");
        const namespace = imports[spec.module];
        if (namespace === null || !["object","function"].includes(typeof namespace)) throw new TypeError("Missing import namespace");
        const func = namespace[spec.name];
        if (spec.kind !== "function" || spec.result === "?") throw new LinkError("Unsupported WebAssembly import");
        if (typeof func !== "function") throw new LinkError("Imported function must be callable");
        bindings.push({func,result:spec.result});
      }
      if (meta.exports.some(e => e.sig.includes("?"))) throw new LinkError("Unsupported WebAssembly export");
      const state = Object.create(null);
      state.bindings = bindings;
      try { host(2, state, module); }
      catch (e) { throw new RuntimeError(e.message); }
      const exports = Object.create(null), values = new Map();
      for (const spec of meta.exports) {
        const id = spec.kind + spec.index;
        if (!values.has(id)) values.set(id, exported(state, spec));
        exports[spec.name] = values.get(id);
      }
      instances.set(this, Object.freeze(exports));
    }
    get exports() {
      if (!instances.has(this)) throw new TypeError("Expected a WebAssembly.Instance");
      return instances.get(this);
    }
  }

  // @ref LLP 0019.003#62-webassembly — a received token has a native
  // binding already. A local clone needs its own binding to the same code.
  if (globalThis.__ibex_cli_handle) globalThis.__ibex_cli_handle._ctx.wasmClone = {
    modules,
    forbidden: v => instances.has(v) || memory.has(v) || tables.has(v) || globals.has(v),
    copy(source) {
      const owner = Object.create(Module.prototype);
      return register(owner,host(10,owner,source));
    },
    receive(owner) {
      Object.setPrototypeOf(owner,Module.prototype);
      return register(owner,host(10,owner));
    }
  };
  const api = {
    validate(value) { return host(0, undefined, bytes(value)); },
    async compile(value) { return new Module(value); },
    async instantiate(value, imports) {
      if (modules.has(value)) return new Instance(value, imports);
      const module = new Module(value);
      return {module, instance:new Instance(module, imports)};
    },
  };
  for (const ctor of [Module, Instance, Memory, Global, Table]) {
    Object.defineProperty(ctor.prototype, Symbol.toStringTag, {value:"WebAssembly." + ctor.name, configurable:true});
  }
  for (const [name, value] of Object.entries({...api, Module, Instance, Memory, Global, Table, CompileError, LinkError, RuntimeError})) {
    Object.defineProperty(api, name, {value, configurable:true, writable:true, enumerable:false});
  }
  Object.defineProperty(api, Symbol.toStringTag, {value:"WebAssembly", configurable:true});
  Object.defineProperty(globalThis, "WebAssembly", {value:api, configurable:true, writable:true});
}
