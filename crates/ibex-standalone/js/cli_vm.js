// @ref LLP 0019.003#63-script-contexts — native source files alone install
// this module. Never evaluate a script by passing it to the host's eval.
export function init(host,connect,createRepl) {
  const {queueMicrotask,ArrayBuffer,setImmediate} = globalThis;
  const ctx = globalThis.__ibex_cli_handle._ctx;
  ctx.contextReference = connect.reference;
  ctx.walkContextGraph = connect.walk;
  const {serialize,deserialize} = ctx.modules["node:v8"];
  const {isProxy,isDate,isRegExp} = ctx.modules["node:util"].types;
  const contexts = new WeakMap();
  const movePort = ctx.movePort;
  delete ctx.movePort;
  ctx.modules["node:worker_threads"].moveMessagePortToContext = function moveMessagePortToContext(port,context) {
    return movePort(port,contexts.get(context)?.ports);
  };
  const constants = Object.freeze(Object.assign(Object.create(null), {
    DONT_CONTEXTIFY:Symbol("vm_context_no_contextify"),
    USE_MAIN_CONTEXT_DEFAULT_LOADER:Symbol("vm_dynamic_import_main_context_default"),
  }));
  function fail(code,message,C = TypeError) { throw Object.assign(new C(message),{code}); }
  function options(value,filename = false) {
    if (filename && typeof value === "string") return {filename:value};
    if (value === undefined) return {};
    if (value === null || typeof value !== "object") throw ctx.argumentTypeError("options","object",value);
    return value;
  }
  function option(opts,key,type,fallback) {
    const value = opts[key];
    if (value === undefined) return fallback;
    if (typeof value !== type) throw ctx.argumentTypeError("options."+key,type,value);
    return value;
  }
  function offset(opts,key) {
    const value = option(opts,key,"number",0);
    if (!Number.isInteger(value) || value < -2147483648 || value > 2147483647)
      fail("ERR_OUT_OF_RANGE","Invalid options."+key,RangeError);
    return value;
  }
  // @ref LLP 0019.003#63-script-contexts — preserve the loader and
  // referrer of the creating script independently of the target global.
  const link = globalThis.__ibex_link_source;
  let warned = false;
  async function missingImport(spec) {
    `${spec}`;
    fail("ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING","A dynamic import callback was not specified.");
  }
  async function missingFlag(spec) {
    `${spec}`;
    fail("ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG",
      "A dynamic import callback was invoked without --experimental-vm-modules");
  }
  function importer(o,file = "") {
    const load = o.importModuleDynamically;
    if (load === undefined) return missingImport;
    if (typeof load === "function") return missingFlag;
    if (load !== constants.USE_MAIN_CONTEXT_DEFAULT_LOADER)
      throw ctx.argumentTypeError("options.importModuleDynamically","function",load);
    return async (spec,opts) => {
      const name = `${spec}`;
      if (!warned) {
        warned = true;
        ctx.proc.emitWarning("vm.USE_MAIN_CONTEXT_DEFAULT_LOADER is an experimental feature and might change at any time",
          "ExperimentalWarning");
      }
      const url = file.startsWith("file:") ? file : ctx.pathToFileURL(
        ctx.modules["node:path"].isAbsolute(file) ? file : ctx.proc.cwd()+"/").href;
      return link.importFile(url,name,opts);
    };
  }
  // @ref LLP 0019.003#63-script-contexts — collect magic comments from
  // the parser and keep the original filename private to the compiled code.
  function compile(code,o,params) {
    const script = params === undefined;
    const file = option(o,"filename","string",script ? "evalmachine.<anonymous>" : "");
    const line = offset(o,"lineOffset"), column = offset(o,"columnOffset");
    const cached = o.cachedData;
    if (cached !== undefined && !ArrayBuffer.isView(cached))
      throw ctx.argumentTypeError("options.cachedData","an instance of Buffer, TypedArray, or DataView",cached);
    option(o,"produceCachedData","boolean");
    const load = importer(o,file);
    const meta = Object.create(null);
    meta.bytes = host(script ? 1 : 4,code,file,line,column,meta,params);
    if (meta.usesImport) meta.load = load;
    if (meta.sourceURL !== undefined) meta.filename = file;
    if (cached !== undefined) meta.cachedDataRejected = true;
    return meta;
  }
  function timeout(opts) {
    const n = opts.timeout;
    option(opts,"displayErrors","boolean");
    option(opts,"breakOnSigint","boolean");
    if (n === undefined) return 0;
    if (typeof n !== "number") fail("ERR_INVALID_ARG_TYPE","timeout must be a number");
    if (!Number.isInteger(n) || n < 1 || n > 4294967295)
      fail("ERR_OUT_OF_RANGE","Invalid timeout",RangeError);
    return n;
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
    const evalImport = importer(opts);
    option(opts,"name","string");
    option(opts,"origin","string");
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
    const values = connect(sandbox,false,operation => run(undefined,0,operation),undefined,
      value => isProxy(value) ? -1 : isDate(value) ? -16 : isRegExp(value) ? -10 : 0);
    function dispatch(data) {
      const [changes,operation] = deserialize(data);
      values.update(changes);
      return serialize(values.invoke(operation));
    }
    let evalLoader = values.encode(evalImport);
    let scheduleGC = ctx.exposeGC ? values.encode(fn => { setImmediate(fn); }) : undefined;
    function run(bytes,ms,operation,load,file) {
      const input = serialize([values.changes(),operation,load && values.encode(load),evalLoader,scheduleGC]);
      const output = host(3,sandbox,bytes,input,ms,strings,dispatch,afterEvaluate,wasm,file);
      evalLoader = scheduleGC = undefined;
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
    run.ports = values;
    contexts.set(context,run);
    return context;
  }

  function transfer(sandbox,meta,ms) {
    const run = contexts.get(sandbox);
    if (!run) fail("ERR_INVALID_ARG_TYPE",!sandbox || typeof sandbox !== "object" ?
      'The "contextifiedObject" argument must be of type object' :
      'The "contextifiedObject" argument must be an vm.Context');
    return run(meta.bytes,ms,undefined,meta.load,meta.filename);
  }

  class Script {
    #compiled;
    constructor(code,opts) {
      const meta = this.#compiled = compile(String(code),options(opts,true));
      this.sourceURL = meta.sourceURL;
      this.sourceMapURL = meta.sourceMapURL;
      if (meta.cachedDataRejected) this.cachedDataRejected = true;
    }
    runInThisContext(opts) {
      return host(2,this.#compiled.bytes,timeout(options(opts)),this.#compiled.filename,this.#compiled.load);
    }
    runInContext(sandbox,opts) {
      return transfer(sandbox,this.#compiled,timeout(options(opts)));
    }
    runInNewContext(sandbox,opts) {
      if (typeof this?.runInContext !== "function") throw new TypeError("this.runInContext is not a function");
      const config = options(opts);
      return this.runInContext(createContext(sandbox, {
        name:option(config,"contextName","string"),origin:option(config,"contextOrigin","string"),
        codeGeneration:config.contextCodeGeneration, microtaskMode:config.microtaskMode,
      }),opts);
    }
  }
  function createScript(code,opts) { return new Script(code,opts); }
  function runInContext(code,sandbox,opts) { return new Script(code,opts).runInContext(sandbox,options(opts,true)); }
  function runInNewContext(code,sandbox,opts) { return new Script(code,opts).runInNewContext(sandbox,options(opts,true)); }
  function runInThisContext(code,opts) { return new Script(code,opts).runInThisContext(options(opts,true)); }
  function compileFunction(code,params = [],opts) {
    if (typeof code !== "string" || !Array.isArray(params) || params.some(p => typeof p !== "string"))
      fail("ERR_INVALID_ARG_TYPE","Expected a string body and a list of parameter names");
    const o = options(opts);
    if (o.contextExtensions?.length) fail("ERR_NOT_IMPLEMENTED","Unsupported context extensions",Error);
    const meta = compile(code,o,params.join(","));
    const fn = o.parsingContext === undefined ? host(2,meta.bytes,0,meta.filename,meta.load) : transfer(o.parsingContext,meta,0);
    if (meta.cachedDataRejected) fn.cachedDataRejected = true;
    return fn;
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
  return missingImport;
}
