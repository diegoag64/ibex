// @ref LLP 0019.003#62-webassembly — linked only into the optional source host.
export function init(host) {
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
      let fields;
      try { fields = host(1, this, src); }
      catch (e) { throw new CompileError(e.message); }
      const imports = [], exports = [];
      for (let i = 0; i < fields.length; i += 4) {
        const kind = fields[i], name = fields[i+1], index = fields[i+2], sig = fields[i+3];
        if (kind === "import") imports.push({module:name, name:index, kind:sig});
        else exports.push({name, kind, index, sig});
      }
      modules.set(this, {imports, exports});
    }
    static imports(module) { return info(module).imports.map(x => ({...x})); }
    static exports(module) { return info(module).exports.map(({name, kind}) => ({name, kind})); }
  }

  const token = {};
  const memory = new WeakMap();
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

  function exported(state, spec) {
    if (spec.kind === "memory") return new Memory(token, state);
    if (spec.kind === "global") return new Global(token, state, spec);
    const fn = (...args) => {
      const params = [];
      for (let i = 0; i < spec.sig.length; i++) params.push(scalar(spec.sig[i], args[i]));
      try { return host(3, state, spec.name, state.buffer, ...params); }
      catch (e) { throw new RuntimeError(e.message); }
      finally { if (state.buffer?.detached) state.buffer = undefined; }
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
      if (meta.imports.length) {
        if (imports === undefined) throw new TypeError("Missing WebAssembly imports");
        const first = imports[meta.imports[0].module];
        if (first === null || !["object","function"].includes(typeof first)) throw new TypeError("Missing import namespace");
        throw new LinkError("WebAssembly imports are unavailable");
      }
      if (meta.exports.some(e => e.sig.includes("?"))) throw new LinkError("Unsupported WebAssembly export");
      const state = Object.create(null);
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

  const api = {
    validate(value) { return host(0, undefined, bytes(value)); },
    async compile(value) { return new Module(value); },
    async instantiate(value, imports) {
      if (modules.has(value)) return new Instance(value, imports);
      const module = new Module(value);
      return {module, instance:new Instance(module, imports)};
    },
  };
  for (const ctor of [Module, Instance, Memory, Global]) {
    Object.defineProperty(ctor.prototype, Symbol.toStringTag, {value:"WebAssembly." + ctor.name, configurable:true});
  }
  for (const [name, value] of Object.entries({...api, Module, Instance, Memory, Global, CompileError, LinkError, RuntimeError})) {
    Object.defineProperty(api, name, {value, configurable:true, writable:true, enumerable:false});
  }
  Object.defineProperty(api, Symbol.toStringTag, {value:"WebAssembly", configurable:true});
  Object.defineProperty(globalThis, "WebAssembly", {value:api, configurable:true, writable:true});
}
