// @ref LLP 0019.003#6-source-loader — only trusted file runs with worker
// support install this code. The hook realm and application never share JS values.
export function init(load, inspectModule) {
  const ctx = globalThis.__ibex_cli_handle._ctx;
  const {modules, proc, Buffer, pathResolve, pathDirname, pathToFileURL, fileURLToPath} = ctx;
  const {MessageChannel} = modules["node:worker_threads"];
  const Module = modules["node:module"];
  const link = globalThis.__ibex_link_source;
  const loaderPort = ctx.loaderPort;
  const baseURL = () => pathToFileURL(pathResolve(proc.cwd(), "index.js")).href;
  const failure = (code, message) => Object.assign(new Error(message), {code});

  function formatFor(file) {
    if (/\.mjs$/.test(file)) return "module";
    if (/\.cjs$/.test(file)) return "commonjs";
    if (/\.json$/.test(file)) return "json";
    if (/\.mts$/.test(file)) return "module-typescript";
    if (/\.cts$/.test(file)) return "commonjs-typescript";
    if (/\.ts$/.test(file)) return (inspectModule(file) || "commonjs") + "-typescript";
    if (/\.js$/.test(file)) return inspectModule(file);
  }
  function resolveDefault(spec, {parentURL}) {
    if (spec.startsWith("node:") || Module.isBuiltin(spec)) {
      return {url:spec.startsWith("node:") ? spec : "node:" + spec, format:"builtin"};
    }
    if (/^[a-z][a-z\d+.-]*:/i.test(spec) && !spec.startsWith("file:")) return {url:spec};
    const parent = parentURL || baseURL();
    const file = /^(?:\.{0,2}\/|file:)/.test(spec) ? new URL(spec,parent) : undefined;
    const dir = file ? pathDirname(fileURLToPath(file)) : pathDirname(fileURLToPath(parent));
    const resolved = load(dir, file ? fileURLToPath(file) : spec, true);
    if (!resolved) {
      const error = failure("ERR_MODULE_NOT_FOUND", "Cannot find module '" + spec + "' imported from " + parent);
      if (file) error.url = file.href;
      throw error;
    }
    const url = pathToFileURL(resolved);
    if (file) {
      if (file.search) url.search = file.search;
      if (file.hash) url.hash = file.hash;
    }
    return {url:url.href,format:formatFor(resolved)};
  }
  function loadDefault(url, {format,importAttributes}) {
    if (url.startsWith("node:")) return {format:"builtin",responseURL:url,source:null};
    if (url.startsWith("data:")) {
      const comma = url.indexOf(",");
      const mime = url.slice(5,comma);
      if (comma < 0 || !/^(?:(?:text|application)\/javascript|application\/json)(?:;|$)/i.test(mime))
        throw failure("ERR_UNKNOWN_MODULE_FORMAT","Unsupported data URL format");
      const text = decodeURIComponent(url.slice(comma+1).split(/[?#]/)[0]);
      const source = Buffer.from(text, mime.endsWith(";base64") ? "base64" : "utf8");
      return {format:format || (mime.startsWith("application/json") ? "json" : "module"),responseURL:url,source};
    }
    if (!url.startsWith("file:")) throw failure("ERR_UNSUPPORTED_ESM_URL_SCHEME","Cannot load " + url);
    const file = fileURLToPath(url);
    format ||= formatFor(file);
    if (format === "json" && importAttributes?.type !== "json")
      throw Object.assign(new TypeError("JSON module requires an import attribute of type json"),{code:"ERR_IMPORT_ATTRIBUTE_MISSING"});
    if (!format && !/\.js$/.test(file))
      throw failure("ERR_UNKNOWN_FILE_EXTENSION","Unknown file extension for " + file);
    const source = format === "commonjs" ? null : ctx.readFileSync(file);
    return {responseURL:url,format:format || "detect",source};
  }

  const hooks = [];
  async function dispatch(kind, input, context, index = hooks.length - 1) {
    while (index >= 0 && !hooks[index][kind]) --index;
    if (index < 0) return kind === "resolve" ? resolveDefault(input,context) : loadDefault(input,context);
    let delegated = false;
    function next(value, overrides) {
      delegated = true;
      return dispatch(kind, value, {...context,...overrides}, index - 1);
    }
    const fn = hooks[index][kind];
    const result = await fn(input, context, next);
    if (!result || typeof result !== "object")
      throw failure("ERR_INVALID_RETURN_VALUE","Expected an object from the " + kind + " hook");
    if (!delegated && result.shortCircuit !== true)
      throw failure("ERR_LOADER_CHAIN_INCOMPLETE",kind + " did not call the next hook or short circuit");
    if (kind === "resolve" && typeof result.url !== "string")
      throw failure("ERR_INVALID_RETURN_PROPERTY_VALUE","Expected a URL string from the resolve hook");
    return result;
  }

  if (loaderPort) {
    // While processing requests, the hooks' own timers, I/O and channels
    // determine liveness. An abandoned promise must not strand register().
    const pending = new Set();
    function finishPending(message) {
      for (const reply of pending) {
        reply.postMessage(message);
        reply.close();
      }
      pending.clear();
      loaderPort.ref();
    }
    proc.on("beforeExit", () => finishPending({
      error:new Error("Async loader request never settled"),code:"ERR_ASYNC_LOADER_REQUEST_NEVER_SETTLED",
    }));
    proc.on("exit", code => finishPending({exit:code}));
    loaderPort.on("message",async ({reply,kind,input,context}) => {
      pending.add(reply);
      loaderPort.unref();
      try {
        let value;
        if (kind === "register") {
          const {parentURL,data} = context;
          const root = await resolve(input,parentURL);
          const ns = !hooks.length && root.url.startsWith("file:")
            ? await link.importFile(parentURL || baseURL(),root.url)
            : await compile(root,root.importAttributes || {});
          if (ns.initialize) await ns.initialize(data);
          hooks.push({resolve:ns.resolve, load:ns.load});
        } else {
          value = await dispatch(kind,input,context);
        }
        reply.postMessage({value});
      } catch (error) {
        try { reply.postMessage({error,code:error?.code,url:error?.url}); }
        catch { reply.postMessage({error:modules["node:util"].inspect(error)}); }
      } finally {
        pending.delete(reply);
        if (!pending.size) loaderPort.ref();
        reply.close();
      }
    });
  }

  // Registration is synchronous. Normal imports await a reply without
  // blocking timers, application messages or simultaneous importers.
  let worker;
  function unpack(message) {
    if ("exit" in message) return proc.exit(message.exit);
    if ("error" in message) {
      const {error,code,url} = message;
      if (code !== undefined) error.code = code;
      if (url !== undefined) error.url = url;
      throw error;
    }
    return message.value;
  }
  function request(kind,input,context,transfer = []) {
    if (loaderPort) return dispatch(kind,input,context);
    const {port1,port2} = new MessageChannel();
    try {
      worker.postMessage({kind,input,context,reply:port2},[port2,...transfer]);
    } catch (e) {
      port1.close();
      port2.close();
      throw e;
    }
    if (kind === "register") {
      try { return unpack(ctx.waitForRegistration(port1)); }
      finally { port1.close(); }
    }
    return new Promise((resolve,reject) => {
      port1.once("message", message => {
        try { resolve(unpack(message)); }
        catch (e) { reject(e); }
        finally { port1.close(); }
      });
      port1.once("close", () => reject(failure("ERR_WORKER_NOT_RUNNING","Loader thread exited")));
    });
  }

  const sources = new Map(), imports = new Map();
  const virtual = new Map(), originals = new Map();
  function identity(url,format) {
    if (url.startsWith("node:")) return url;
    if (url.startsWith("file:") && !/[?#]/.test(url)) return fileURLToPath(url);
    if (!virtual.has(url)) {
      const id = "/__ibex_hooks/" + virtual.size + (format === "json" ? ".json" : ".mjs");
      virtual.set(url,id);
      originals.set(pathToFileURL(id).href,url);
    }
    return virtual.get(url);
  }
  ctx.originalModuleURL = url => originals.get(url) ?? url;
  function resolve(spec,parentURL,importAttributes = {}) {
    return request("resolve",spec,{parentURL,importAttributes,
      conditions:["node","import","module-sync","node-addons"]});
  }
  async function read(resolution,attributes) {
    const {url} = resolution;
    const result = await request("load",url,{format:resolution.format,importAttributes:attributes});
    const {format} = result;
    if (format === "builtin") return {format};
    if (!["module","commonjs","module-typescript","commonjs-typescript","json","detect"].includes(format))
      throw failure("ERR_UNKNOWN_MODULE_FORMAT","Unknown module format " + format + " for " + url);
    let source = result.source;
    const delegated = source == null && format === "commonjs";
    if (delegated) source = ctx.readFileSync(fileURLToPath(url),"utf8");
    if (source instanceof ArrayBuffer || ArrayBuffer.isView(source))
      source = Buffer.from(source).toString("utf8");
    if (typeof source !== "string")
      throw failure("ERR_INVALID_RETURN_PROPERTY_VALUE","Expected module source from the load hook");
    return {source,format,delegated};
  }
  async function compile(root,attributes) {
    const rows = [], seen = new Set();
    async function visit(resolution,attrs) {
      const {url} = resolution;
      if (!sources.has(url)) sources.set(url,read(resolution,attrs));
      const {source,format,delegated} = await sources.get(url);
      const id = identity(url,format);
      if (seen.has(id) || format === "builtin") return id;
      seen.add(id);
      const custom = delegated && ctx.hasCustomLoader(modules["node:path"].extname(id));
      rows.push(format,id,custom ? "" : source);
      if (format !== "module" && format !== "module-typescript" && format !== "detect") return id;
      const resolved = new Set();
      const requests = inspectModule(id,source);
      for (let i = 0; i < requests.length;) {
        const spec = requests[i++], count = Number(requests[i++]);
        const attributes = Object.create(null);
        for (let j = 0; j < count; j++) {
          const key = requests[i++];
          attributes[key] = requests[i++];
        }
        if (resolved.has(spec)) continue;
        resolved.add(spec);
        const target = await resolve(spec,url,attributes);
        const child = await visit(target,target.importAttributes || attributes);
        rows.push("edge",id,spec,child);
      }
      return id;
    }
    const id = await visit(root,attributes);
    return ctx.importHookGraph(id,rows);
  }
  async function importWithHooks(base,spec,options) {
    const attrs = options?.with || {};
    const root = await resolve(spec,ctx.originalModuleURL(base),attrs);
    if (!imports.has(root.url)) imports.set(root.url,compile(root,root.importAttributes || attrs));
    return imports.get(root.url);
  }

  if (loaderPort) return;
  Module.register = function register(specifier, parentURL, options) {
    if (parentURL && typeof parentURL === "object" && !(parentURL instanceof URL)) {
      options = parentURL;
      parentURL = options.parentURL;
    }
    if (!worker) {
      if (!proc.noDeprecation)
        proc.emitWarning("`module.register()` is deprecated. Use `module.registerHooks()` instead.",
          "DeprecationWarning","DEP0205");
      worker = ctx.loaderWorker();
      worker.unref();
    }
    request("register",String(specifier),{parentURL:parentURL ? String(parentURL) : undefined,
      data:options?.data},options?.transferList);
    ctx.hookImport = importWithHooks;
  };
}
