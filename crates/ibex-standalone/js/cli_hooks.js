// @ref LLP 0019.003#6-source-loader — trusted file runs only. Synchronous
// hooks run in the caller's realm. Asynchronous hooks live in a private worker.
export function init(inspectModule, stripTypes) {
  const {URL} = globalThis;
  const ctx = globalThis.__ibex_cli_handle._ctx;
  const {modules, proc, Buffer, pathResolve, pathDirname, pathToFileURL, fileURLToPath} = ctx;
  const {MessageChannel} = modules["node:worker_threads"];
  const Module = modules["node:module"];
  const link = globalThis.__ibex_link_source;
  const loaderPort = ctx.loaderPort;
  const baseURL = () => pathToFileURL(pathResolve(proc.cwd(), "index.js")).href;
  const failure = (code, message) => Object.assign(new Error(message), {code});

  // @ref LLP 0019.003#6-source-loader — stripping text is independent of
  // automatic TypeScript loading. It neither evaluates nor resolves imports.
  let warnedStrip = false;
  Module.stripTypeScriptTypes = function stripTypeScriptTypes(code, options = {}) {
    if (!warnedStrip) {
      warnedStrip = true;
      proc.emitWarning("stripTypeScriptTypes is an experimental feature and might change at any time",
        "ExperimentalWarning",stripTypeScriptTypes);
    }
    if (typeof code !== "string") throw ctx.argumentTypeError("code","string",code);
    if (options === null || typeof options !== "object" || Array.isArray(options))
      throw ctx.argumentTypeError("options","object",options);
    const {sourceMap=false,sourceUrl="",mode="strip"} = options;
    function invalid(key, expected, value) {
      throw Object.assign(new TypeError("The property 'options."+key+"' must be one of: "+
        expected+". Received "+modules["node:util"].inspect(value)), {code:"ERR_INVALID_ARG_VALUE"});
    }
    if (mode !== "strip") invalid("mode","'strip'",mode);
    if (typeof sourceUrl !== "string") throw ctx.argumentTypeError("options.sourceUrl","string",sourceUrl);
    if (sourceMap !== false) invalid("sourceMap","false, undefined",sourceMap);
    const text = stripTypes(code);
    return sourceUrl ? text+"\n\n//# sourceURL="+sourceUrl : text;
  };

  ctx.inModulePackage = file => inspectModule(file) === "module";
  ctx.isTypeScriptFile = file => /\.(?:[cm]?ts|tsx)$/.test(file);
  ctx.unknownExtension = file => Object.assign(
    new TypeError('Unknown file extension "' + modules["node:path"].extname(file) + '" for ' + file),
    {code:"ERR_UNKNOWN_FILE_EXTENSION"});
  function formatFor(file) {
    if (/\.mjs$/.test(file)) return "module";
    if (/\.cjs$/.test(file)) return "commonjs";
    if (/\.json$/.test(file)) return "json";
    if (proc.features.typescript) {
      if (/\.mts$/.test(file)) return "module-typescript";
      if (/\.cts$/.test(file)) return "commonjs-typescript";
      if (/\.ts$/.test(file)) return (inspectModule(file) || "commonjs") + "-typescript";
    }
    if (/\.js$/.test(file)) return inspectModule(file);
  }
  function conditionsFor({conditions}) {
    if (conditions !== undefined && (!Array.isArray(conditions) || conditions.some(c => typeof c !== "string")))
      throw Object.assign(new TypeError("Expected an array of conditions"), {code:"ERR_INVALID_ARG_VALUE"});
    return conditions;
  }
  function resolveDefault(spec, context) {
    const {parentURL} = context;
    if (spec.startsWith("node:") || Module.isBuiltin(spec)) {
      return {url:spec.startsWith("node:") ? spec : "node:" + spec, format:"builtin"};
    }
    const conditions = conditionsFor(context);
    const require = conditions?.includes("require");
    const absolute = require && modules["node:path"].isAbsolute(spec);
    if (!absolute && /^[a-z][a-z\d+.-]*:/i.test(spec) && !spec.startsWith("file:")) return {url:spec};
    const parent = parentURL || baseURL();
    // An absolute CommonJS filename is a filesystem path even when the
    // caller is a virtual module whose URL contains a different root.
    const file = absolute ? pathToFileURL(spec)
      : /^(?:\.{0,2}\/|file:)/.test(spec) ? new URL(spec,parent) : undefined;
    if (file && file.protocol !== "file:") return {url:file.href};
    const filename = fileURLToPath(file || parent);
    const dir = filename.endsWith(modules["node:path"].sep) ? filename : pathDirname(filename);
    const resolved = ctx.resolveHookPath(dir, file ? fileURLToPath(file) : spec, !require, conditions, !parentURL);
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
  // @ref LLP 0019.003#6-source-loader — validation also applies to a
  // cached namespace. User hooks can supply their own attribute policy.
  function validateKeys(attrs) {
    if (attrs && Object.keys(attrs).some(k => k !== "type"))
      throw Object.assign(new TypeError("Unsupported import attribute"), {code:"ERR_IMPORT_ATTRIBUTE_UNSUPPORTED"});
  }
  function validateImportAttributes(json, attrs) {
    validateKeys(attrs);
    const type = attrs?.type;
    let code;
    if (type !== undefined && type !== "json") code = "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED";
    else if (json && type === undefined) code = "ERR_IMPORT_ATTRIBUTE_MISSING";
    else if (!json && type === "json") code = "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE";
    if (code) throw Object.assign(new TypeError(code === "ERR_IMPORT_ATTRIBUTE_MISSING"
      ? "JSON module requires an import attribute of type json" : "Invalid import attributes"), {code});
  }
  ctx.validateImportAttributes = validateImportAttributes;
  function loadDefault(url, {format,importAttributes}, sync = false) {
    if (url.startsWith("node:")) return {format:"builtin",responseURL:url,source:null};
    if (url.startsWith("data:")) {
      const comma = url.indexOf(",");
      const mime = url.slice(5,comma).toLowerCase();
      if (comma < 0 || !/^(?:(?:text|application)\/javascript|application\/json)(?:;|$)/.test(mime))
        throw failure("ERR_UNKNOWN_MODULE_FORMAT","Unsupported data URL format");
      format ||= mime.startsWith("application/json") ? "json" : "module";
      validateImportAttributes(format === "json", importAttributes);
      const text = decodeURIComponent(url.slice(comma+1).split(/[?#]/)[0]);
      const source = Buffer.from(text, mime.endsWith(";base64") ? "base64" : "utf8");
      return {format,responseURL:url,source};
    }
    if (!url.startsWith("file:")) throw failure("ERR_UNSUPPORTED_ESM_URL_SCHEME","Cannot load " + url);
    const file = fileURLToPath(url);
    format ||= formatFor(file);
    validateImportAttributes(format === "json", importAttributes);
    if (!format && !/\.js$/.test(file)) throw ctx.unknownExtension(file);
    const source = format === "commonjs" && !sync ? null : ctx.readFileSync(file);
    return {responseURL:url,format:format || "detect",source};
  }

  const hooks = [];
  let warnedAssertions = false, warnedGlobalPreload = false;
  function warnAssertions() {
    if (warnedAssertions) return;
    warnedAssertions = true;
    proc.emitWarning("Use `importAttributes` instead of `importAssertions`", "ExperimentalWarning");
  }
  // @ref LLP 0019.003#6-source-loader — hooks can also return the old
  // spelling or supply it in a new context to the next hook.
  function normalizeAttributes(value) {
    if (!value || !Object.prototype.propertyIsEnumerable.call(value,"importAssertions")) return value;
    warnAssertions();
    const {importAssertions,...rest} = value;
    rest.importAttributes ??= importAssertions;
    return rest;
  }
  function hookContext(state) {
    const value = {...state};
    Object.defineProperty(value, "importAssertions", {
      configurable:true,
      get() { warnAssertions(); return this.importAttributes; },
      set(attrs) { warnAssertions(); this.importAttributes = attrs; }
    });
    return value;
  }
  async function dispatch(kind, input, context, index = hooks.length - 1) {
    while (index >= 0 && !hooks[index][kind]) --index;
    if (index < 0) return kind === "resolve" ? resolveDefault(input,context) : loadDefault(input,context);
    const hook = hooks[index];
    const resolving = kind === "resolve";
    const label = () => hook.url + " '" + kind + "' hook's " + (resolving ? "nextResolve()" : "nextLoad()");
    const state = hookContext(context);
    let delegated = false;
    function delegate(value, overrides) {
      if (typeof value !== "string" || (overrides !== undefined &&
          (!overrides || typeof overrides !== "object" || Array.isArray(overrides)))) {
        const field = typeof value === "string" ? "context" : resolving ? "specifier" : "url";
        throw Object.assign(new TypeError("Invalid " + label() + " " + field), {code:"ERR_INVALID_ARG_TYPE"});
      }
      if (!resolving && !URL.canParse(value))
        throw failure("ERR_INVALID_ARG_VALUE", label() + " url must be absolute");
      delegated = true;
      return dispatch(kind, value, {...state,...normalizeAttributes(overrides)}, index - 1);
    }
    const next = resolving
      ? async function nextResolve(specifier, ctx) { return delegate(specifier,ctx); }
      : async function nextLoad(url, ctx) { return delegate(url,ctx); };
    const fn = hook[kind];
    const result = await fn(input, state, next);
    if (!result || typeof result !== "object")
      throw failure("ERR_INVALID_RETURN_VALUE","Expected an object from " + label() + ", got " + String(result));
    if (!delegated && result.shortCircuit !== true)
      throw failure("ERR_LOADER_CHAIN_INCOMPLETE",hook.url + " '" + kind + "' did not call the next hook or short circuit");
    if (kind === "resolve" && (typeof result.url !== "string" || !URL.canParse(result.url)))
      throw failure("ERR_INVALID_RETURN_PROPERTY_VALUE","Expected an absolute URL from the resolve hook in " + hooks[index].url);
    if (result.format != null && typeof result.format !== "string")
      throw failure("ERR_INVALID_RETURN_PROPERTY_VALUE","Expected a string format from the " + kind + " hook");
    return resolving ? normalizeAttributes(result) : result;
  }

  if (loaderPort) {
    // While processing requests, the hooks' own timers, I/O and channels
    // determine liveness. An abandoned promise must not strand register().
    const pending = new Map();
    function finishPending(message) {
      for (const [reply, synchronous] of pending) {
        // Only a synchronous caller needs an error to end its wait. An
        // asynchronous import can still resume if another request wakes us.
        if (!synchronous && !("exit" in message)) {
          reply.postMessage({idle:true});
          continue;
        }
        reply.postMessage(message);
        reply.close();
        pending.delete(reply);
      }
      loaderPort.ref();
    }
    proc.on("beforeExit", () => finishPending({
      error:new Error("Async loader request never settled"),code:"ERR_ASYNC_LOADER_REQUEST_NEVER_SETTLED",
    }));
    proc.on("exit", code => finishPending({exit:code}));
    loaderPort.on("message",async ({reply,kind,input,context,synchronous}) => {
      pending.set(reply,synchronous);
      loaderPort.unref();
      try {
        let value;
        if (kind === "register") {
          const preload = ctx.preloadLoader;
          delete ctx.preloadLoader;
          preload?.();
          const {parentURL,data} = context;
          const root = await resolve(input,parentURL);
          const ns = root.url.startsWith("file:") && (!hooks.length || ctx.hasLiveESM(identity(root.url,root.format)))
            ? await link.importFile(parentURL || baseURL(),root.url)
            : await compile(root,root.importAttributes || {});
          const {initialize} = ns;
          if (initialize) await initialize(data);
          if (!initialize && ns.globalPreload && !warnedGlobalPreload) {
            warnedGlobalPreload = true;
            proc.emitWarning("`globalPreload` has been removed; use `initialize` instead", "UnsupportedWarning");
          }
          hooks.push({url:root.url, resolve:ns.resolve, load:ns.load});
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
  function request(kind,input,context,transfer = [], wait = false) {
    // Conditions are part of synchronous load but only asynchronous resolve.
    // Strip them once at the boundary. Preserve fields supplied by next().
    if (kind === "load") {
      context = {...context};
      delete context.conditions;
    } else if (kind === "resolve") {
      // Preserve Node's observable key order and any fields added by a hook.
      const {conditions, importAttributes, parentURL} = context;
      context = {conditions, importAttributes, parentURL, ...context};
    }
    if (loaderPort) return dispatch(kind,input,context);
    const {port1,port2} = new MessageChannel();
    const synchronous = kind === "register" || wait;
    try {
      worker.postMessage({kind,input,context,reply:port2,synchronous},[port2,...transfer]);
    } catch (e) {
      port1.close();
      port2.close();
      throw e;
    }
    if (synchronous) {
      try { return unpack(ctx.waitForRegistration(port1)); }
      finally { port1.close(); }
    }
    return new Promise((resolve,reject) => {
      port1.on("message", message => {
        if (message.idle) { port1.unref(); return; }
        try { resolve(unpack(message)); }
        catch (e) { reject(e); }
        finally { port1.close(); }
      });
      port1.once("close", () => reject(failure("ERR_WORKER_NOT_RUNNING","Loader thread exited")));
    });
  }

  const syncHooks = [];
  // Snapshot the chain so registration or removal inside a hook only changes
  // subsequent requests. Each next() inherits the current context.
  function dispatchSync(kind, input, context, fallback) {
    const chain = syncHooks.map(pair => pair[kind]).filter(Boolean);
    function invoke(index, value, state) {
      if (index < 0) return fallback(value, state);
      let delegated = false;
      function next(nextValue, overrides) {
        delegated = true;
        return invoke(index - 1, nextValue, {...state, ...overrides});
      }
      const fn = chain[index];
      const result = fn(value, state, next);
      if (!result || typeof result !== "object")
        throw failure("ERR_INVALID_RETURN_VALUE", "Expected an object from the " + kind + " hook");
      if (!delegated && result.shortCircuit !== true)
        throw failure("ERR_INVALID_RETURN_PROPERTY_VALUE", 'Expected "shortCircuit" from the "' + kind + '" hook');
      if (kind === "resolve" && typeof result.url !== "string")
        throw failure("ERR_INVALID_RETURN_PROPERTY_VALUE", 'Expected a string for "url" from the "resolve" hook');
      if (kind === "load" && result.format !== "builtin" && result.format !== "addon") {
        const source = result.source;
        if (typeof source !== "string" && !(source instanceof ArrayBuffer) && !ArrayBuffer.isView(source))
          throw failure("ERR_INVALID_RETURN_PROPERTY_VALUE", 'Expected a string or buffer for "source" from the "load" hook');
      }
      return result;
    }
    return invoke(chain.length - 1, input, context);
  }

  function importRequest(kind, input, context, wait = false) {
    // A resolve hook may remove the final registration before load runs.
    if (!syncHooks.length && !wait && (worker || loaderPort)) return request(kind, input, context);
    return dispatchSync(kind, input, context, (value, state) => {
      if (worker) return request(kind, value, state, [], true);
      return kind === "resolve" ? resolveDefault(value, state) : loadDefault(value, state, true);
    });
  }
  const sync = proc.features.require_module ? ["module-sync"] : [];
  const importConditions = () => ["node","import",...sync,"node-addons",...ctx.extraConditions];
  function resolve(spec, parentURL, importAttributes = {}, wait = false) {
    return importRequest("resolve", spec, {parentURL, importAttributes, conditions:importConditions()}, wait);
  }
  function resolveMeta(spec, parentURL) {
    try { return resolve(spec, parentURL, {}, true).url; }
    catch (err) {
      if (err.code === "ERR_MODULE_NOT_FOUND" && err.url) return err.url;
      throw err;
    }
  }

  const sources = new Map(), imports = new Map();
  const asyncRequires = ctx.asyncRequires = new Set();
  const virtual = new Map(), originals = new Map();
  function identity(url, format, variant = "") {
    if (format === "builtin") return url;
    if (format === "commonjs" && url.startsWith("file:") && !ctx.hookImport)
      return fileURLToPath(url);
    if (url.startsWith("data:") && format !== "json" && !variant) return url;
    if (format === "commonjs" && !/^(?:node|file|data):/.test(url) && !url.endsWith(".json")) return url;
    const retyped = url.endsWith(".json") && format && format !== "json";
    if (url.startsWith("file:") && !/[?#]/.test(url) && !retyped) return fileURLToPath(url);
    const key = (format === "json" ? "json:" : "js:") + variant + "\0" + url;
    if (!virtual.has(key)) {
      const id = "/__ibex_hooks/" + virtual.size + (format === "json" ? ".json" : ".mjs");
      virtual.set(key,id);
      originals.set(ctx.graphURL(id),url);
    }
    return virtual.get(key);
  }
  ctx.originalModuleURL = url => originals.get(url) ?? url;
  ctx.moduleIdentity = identity;
  // Only the compiler knows whether an ambiguous .js file uses module syntax.
  // If it chose CommonJS, restore the filename before binding the initializer.
  ctx.commonJSPath = id => {
    const url = originals.get(ctx.graphURL(id));
    return url?.startsWith("file:") ? fileURLToPath(url) : id;
  };

  function normalize(url, result) {
    const format = result.format || "detect";
    if (format === "builtin") return {format};
    if (!["module","commonjs","module-typescript","commonjs-typescript","json","detect"].includes(format))
      throw failure("ERR_UNKNOWN_MODULE_FORMAT","Unknown module format: " + format + " for " + url);
    let source = result.source;
    const delegated = source == null && format === "commonjs";
    if (delegated) source = ctx.readFileSync(fileURLToPath(url),"utf8");
    if (source instanceof ArrayBuffer || ArrayBuffer.isView(source) ||
        (typeof SharedArrayBuffer !== "undefined" && source instanceof SharedArrayBuffer))
      source = Buffer.from(source.buffer || source, source.byteOffset, source.byteLength).toString("utf8");
    if (typeof source !== "string")
      throw failure("ERR_INVALID_RETURN_PROPERTY_VALUE",
        'Expected text or bytes for "source" from the \'load\' hook, got type ' + typeof source);
    return {source,format,delegated};
  }

  // @ref LLP 0019.003#6-source-loader — both drivers build the same graph.
  // Keep traversal iterative so synchronous require(ESM) needs no event turn.
  function graph() {
    const rows = [], seen = new Set(), pending = [];
    function add(url, {source,format,delegated,inline}, edge, id = identity(url,format)) {
      if (edge) for (const offset of edge.offsets) rows.push("edge",edge.id,offset,id);
      if (seen.has(id) || format === "builtin") return id;
      seen.add(id);
      // A loader that supplied CommonJS source opts the module's nested
      // requires into the worker. A null source delegates to the file loader.
      if (worker && format === "commonjs" && !delegated) asyncRequires.add(id);
      const custom = delegated && ctx.hasCustomLoader(id);
      rows.push(inline ? "inline-" + format : format,id,custom ? "" : source);
      if (!["module","module-typescript","detect","detect-typescript"].includes(format)) return id;
      const resolved = new Map(), children = [];
      const requests = inspectModule(id,source);
      for (let i = 0; i < requests.length;) {
        const offset = requests[i++], spec = requests[i++], count = Number(requests[i++]);
        const attributes = Object.create(null);
        for (let j = 0; j < count; j++) {
          const key = requests[i++];
          attributes[key] = requests[i++];
        }
        const key = spec + "\0" + JSON.stringify(attributes);
        if (!resolved.has(key)) {
          const child = {id,url,spec,attributes,offsets:[]};
          resolved.set(key,child);
          children.push(child);
        }
        resolved.get(key).offsets.push(offset);
      }
      for (let i = children.length - 1; i >= 0; --i) pending.push(children[i]);
      return id;
    }
    return {rows,pending,add};
  }
  function loadImport(resolution, attributes, wait) {
    const context = {format:resolution.format, importAttributes:attributes, conditions:importConditions()};
    return importRequest("load",resolution.url,context,wait);
  }
  function cacheKey(url, attrs) {
    // Reject unknown keys before resolving the MIME type. The loader
    // checks the type value once it knows the format of the resource.
    if (!ctx.hookImport) validateKeys(attrs);
    return url + "\0" + (attrs.type === undefined ? "" : "type:" + attrs.type);
  }
  async function read(resolution, attributes) {
    const {url} = resolution;
    const key = cacheKey(url, attributes);
    if (!sources.has(key)) sources.set(key,loadImport(resolution,attributes,false));
    return normalize(url,await sources.get(key));
  }
  async function compile(root,attributes,entry) {
    const graphPlan = graph();
    const id = graphPlan.add(root.url,entry ?? await read(root,attributes));
    while (graphPlan.pending.length) {
      const edge = graphPlan.pending.pop();
      const target = await resolve(edge.spec,edge.url,edge.attributes);
      const loaded = await read(target,target.importAttributes || edge.attributes);
      graphPlan.add(target.url,loaded,edge);
    }
    return ctx.importHookGraph(id,graphPlan.rows);
  }
  // @ref LLP 0019.003#45-worker-threads — run the same source graph builder
  // for an in-memory root. The parser selects CommonJS or ESM from syntax.
  ctx.startInlineProgram = (filename, source, url, forcedModule) => {
    if (url) return importWithHooks(undefined, url);
    const file = pathToFileURL(filename).href;
    const label = new URL("[eval1]",file).href;
    originals.set(file, label);
    const mode = forcedModule ? "module" : "detect";
    const format = proc.features.typescript && forcedModule !== "module" ? mode + "-typescript" : mode;
    return compile({url:label}, {}, {source,format,inline:true});
  };
  async function importWithHooks(base,spec,options,main = false) {
    const attrs = options?.with || {};
    const root = await resolve(spec,ctx.originalModuleURL(base),attrs);
    if (main) ctx.setResolvedEntry(identity(root.url, root.format), root.url);
    const attributes = root.importAttributes || attrs;
    const key = cacheKey(root.url,attributes);
    if (!imports.has(key) && !root.url.startsWith("node:")) {
      const id = identity(root.url,root.format);
      if (ctx.hasLiveESM(id)) {
        if (!ctx.hookImport) validateImportAttributes(false,attributes);
        return ctx.importHookGraph(id,[]);
      }
    }
    if (!imports.has(key)) imports.set(key,compile(root,attributes));
    return imports.get(key);
  }

  ctx.importURL = importWithHooks;

  function prepareRequire(url, result, id) {
    const plan = graph();
    plan.add(url, normalize(url,result), undefined, id);
    while (plan.pending.length) {
      const edge = plan.pending.pop();
      const target = resolve(edge.spec,edge.url,edge.attributes,true);
      const attrs = target.importAttributes || edge.attributes;
      const loaded = loadImport(target,attrs,true);
      plan.add(target.url,normalize(target.url,loaded),edge);
    }
    return plan.rows;
  }
  function requireWithHooks(spec, parent, resolveFile, onlyResolve, paths) {
    const conditions = ["require","node","node-addons",...sync,...ctx.extraConditions];
    const useWorker = asyncRequires.has(parent.filename);
    const parentURL = ctx.requireURLs.get(parent) ??
      (parent.filename ? ctx.originalModuleURL(ctx.graphURL(parent.filename)) : undefined);
    const resolution = dispatchSync("resolve", spec, {parentURL,conditions}, (name, state) => {
      if (useWorker) return request("resolve",name,{...state,importAttributes:{}},[],true);
      if (name.startsWith("node:")) return {url:name,format:onlyResolve ? undefined : "builtin"};
      if (Module.isBuiltin(name)) return {url:"node:" + name};
      const path = resolveFile(name, !onlyResolve, paths, conditionsFor(state));
      return {url:pathToFileURL(path).href};
    });
    const {url} = resolution;
    const builtin = url.startsWith("node:");
    const file = url.startsWith("file:") ? fileURLToPath(url) : undefined;
    if (onlyResolve) {
      if (builtin && !spec.startsWith("node:") && Module.isBuiltin(url.slice(5))) return url.slice(5);
      return file || url;
    }
    function readRequired() {
      const format = resolution.format || (builtin ? "builtin" : file && (file.endsWith(".node") ? "addon" : formatFor(file)));
      return dispatchSync("load",url,{format,conditions},(name, state) => {
        if (useWorker) return request("load",name,{...state,importAttributes:{}},[],true);
        if (name.startsWith("node:")) return {source:null,format:"builtin"};
        const path = fileURLToPath(name);
        if (state.format === "addon") return {source:null,format:"addon"};
        return {source:ctx.readFileSync(path, "utf8"),format:state.format || formatFor(path)};
      });
    }
    if (!file) {
      const result = readRequired();
      if (result.format === "builtin") return ctx.requireHookGraph(spec,parent,url);
      const id = identity(url,result.format,builtin ? spec : "");
      return ctx.requireHookGraph(spec,parent,id,() => prepareRequire(url,result,id));
    }
    const id = identity(url,resolution.format);
    return ctx.requireHookGraph(spec,parent,id,() => {
      const result = readRequired();
      return result.format === "addon" ? undefined : prepareRequire(url,result,id);
    });
  }

  ctx.workerRequire = requireWithHooks;
  function updateHooks() {
    ctx.hookImport = syncHooks.length || worker ? importWithHooks : undefined;
    ctx.hookResolve = syncHooks.length || worker ? resolveMeta : undefined;
    ctx.hookRequire = syncHooks.length ? requireWithHooks : undefined;
  }
  class ModuleHooks {
    constructor({resolve,load}) {
      for (const fn of [resolve,load]) {
        if (fn != null && typeof fn !== "function")
          throw Object.assign(new TypeError("Expected a hook function"),{code:"ERR_INVALID_ARG_TYPE"});
      }
      this.resolve = resolve;
      this.load = load;
      syncHooks.push(this);
      updateHooks();
    }
    deregister() {
      const index = syncHooks.indexOf(this);
      if (index >= 0) syncHooks.splice(index,1);
      updateHooks();
    }
    [Symbol.dispose]() { this.deregister(); }
  }
  Module.registerHooks = function registerHooks(options) { return new ModuleHooks(options); };

  if (loaderPort || !ctx.loaderWorker) return;
  // @ref LLP 0019.003#6-source-loader — CLI loaders and later register()
  // calls share a worker and one ordered chain of hooks.
  ctx.registerLoaders = (specs, base) => {
    proc.emitWarning("`--experimental-loader` may be removed in the future. " +
      "Use --import with module.registerHooks() for synchronous hooks.", "ExperimentalWarning");
    for (const spec of specs) registerLoader(spec, base);
  };
  function registerLoader(specifier, parentURL, options) {
    if (!worker) {
      worker = ctx.loaderWorker();
      worker.unref();
    }
    request("register",String(specifier),{parentURL:parentURL ? String(parentURL) : undefined,
      data:options?.data},options?.transferList);
    updateHooks();
  }
  Module.register = function register(specifier, parentURL, options) {
    if (parentURL && typeof parentURL === "object" && !(parentURL instanceof URL)) {
      options = parentURL;
      parentURL = options.parentURL;
    }
    if (!worker && !proc.noDeprecation)
      proc.emitWarning("`module.register()` is deprecated. Use `module.registerHooks()` instead.",
        "DeprecationWarning","DEP0205");
    registerLoader(specifier, parentURL, options);
  };
}
