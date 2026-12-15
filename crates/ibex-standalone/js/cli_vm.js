// @ref LLP 0019.003#63-script-contexts — native source files alone install
// this module. Never evaluate a script by passing it to the host's eval.
export function init(host,connect,createRepl) {
  const {queueMicrotask} = globalThis;
  const ctx = globalThis.__ibex_cli_handle._ctx;
  ctx.contextReference = connect.reference;
  ctx.walkContextGraph = connect.walk;
  const {serialize,deserialize} = ctx.modules["node:v8"];
  const contexts = new WeakMap();
  const constants = Object.freeze(Object.assign(Object.create(null), {
    DONT_CONTEXTIFY:Symbol("vm_context_no_contextify"),
  }));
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
    const direct = sandbox === constants.DONT_CONTEXTIFY;
    if (direct) sandbox = {};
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
    const strings = codeGeneration?.strings !== false, wasm = codeGeneration?.wasm !== false;
    const afterEvaluate = microtaskMode === "afterEvaluate";
    let queued = false;
    const values = connect(sandbox,false,operation => run(undefined,0,operation));
    function dispatch(data) {
      const [changes,operation] = deserialize(data);
      values.update(changes);
      return serialize(values.invoke(operation));
    }
    function run(bytes,ms,operation) {
      const input = serialize([values.changes(),operation]);
      const output = host(3,sandbox,bytes,input,ms,strings,dispatch,afterEvaluate,wasm);
      // A thenable can enqueue work long after its script returned, for
      // example when a timer calls a resolver from the other context.
      if (!afterEvaluate && !queued && output[output.length-1]) {
        queued = true;
        queueMicrotask(() => {
          try { run(undefined,0); } finally { queued = false; }
        });
      }
      return values.receive(deserialize(output.subarray(0,output.length-1)));
    }
    // @ref LLP 0019.003#63-script-contexts — the private owner anchors
    // the VM. In direct mode only its global reference escapes.
    const context = direct ? values.globalReference() : sandbox;
    run.preview = values.preview;
    run.complete = values.complete;
    contexts.set(context,run);
    return context;
  }

  function transfer(sandbox,bytes,ms) {
    const run = contexts.get(sandbox);
    if (!run) fail("ERR_INVALID_ARG_TYPE",!sandbox || typeof sandbox !== "object" ?
      'The "contextifiedObject" argument must be of type object' :
      'The "contextifiedObject" argument must be an vm.Context');
    return run(bytes,ms);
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
      const config = options(opts);
      return this.runInContext(createContext(sandbox, {
        codeGeneration:config.contextCodeGeneration, microtaskMode:config.microtaskMode,
      }),opts);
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
  const api = {Script,createScript,createContext,isContext,runInContext,runInNewContext,runInThisContext,compileFunction,constants};
  const Module = ctx.modules["node:module"];
  // Copy descriptors without opening optional modules or issuing the
  // lazy sys deprecation warning when the process starts.
  const modules = Object.create(Object.getPrototypeOf(ctx.modules),Object.getOwnPropertyDescriptors(ctx.modules));
  modules["node:vm"] = api;
  let repl;
  const preview = (context,value,options) => contexts.get(context)?.preview(value,options);
  const complete = (context,value,keys,lexical) => context === globalThis
    ? connect.members(value,keys,lexical,v => connect.reference(v) || modules["node:util"].types.isProxy(v))
    : contexts.get(context)?.complete(value,keys,lexical);
  Object.defineProperty(modules,"node:repl", {
    enumerable:true, get() { return repl ??= createRepl(ctx,api,(source,names = "") => host(5,source,names),preview,complete); },
  });
  ctx.modules = globalThis.__ibex_node_modules = Object.freeze(modules);
  Module.builtinModules = Object.freeze([...Module.builtinModules,"vm","repl"].sort());
}
