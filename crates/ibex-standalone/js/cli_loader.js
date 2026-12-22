// @ref LLP 0019.003#6-source-loader — one filename cache shared by all graphs in this VM.
export function init(nativeLoad, entry, loadAddon, preloads, sourceMapInfo, compileEval, testArgv, testOptions, assertionSites, nativeCache, collect, restricted) {
  const {URL} = globalThis;
  const handle = globalThis.__ibex_cli_handle;
  const ctx = handle._ctx;
  ctx.assertionSites = assertionSites;
  const { modules, pathDirname, pathResolve, fileURLToPath, proc, readFileSync } = ctx;
  const Module = modules["node:module"];
  const {isAbsolute, sep, delimiter} = modules["node:path"];
  // @ref LLP 0019.003#45-worker-threads — a worker program may arrive as
  // source text or a data URL. Neither is an on-disk main module.
  let workerEntry = ctx.workerEntry;
  delete ctx.workerEntry;
  const command = ctx.command;
  delete ctx.command;
  const inline = command || workerEntry?.source !== undefined ? pathResolve(entry, "[eval1]") : undefined;
  const dataURL = workerEntry?.url;
  // Remember the launch path before any preload can chdir or replace argv.
  const fileEntry = !command && !workerEntry && !testArgv && proc.argv[1];
  const requested = fileEntry ? pathResolve(fileEntry) : entry;
  if (fileEntry) proc.argv[1] = requested;
  const lookup = proc.getBuiltinModule;
  Module._cache = Object.create(null);
  // Consume each precompiled initializer once. After eviction a real file may have changed.
  const pending = Object.create(null);
  const redirects = new Map();
  const loadedBuiltins = new Set();
  const moduleLoadList = proc.moduleLoadList = [];
  function noteBuiltin(spec) {
    const name = spec.startsWith("node:") ? spec.slice(5) : spec;
    if (!loadedBuiltins.has(name)) {
      loadedBuiltins.add(name);
      moduleLoadList.push("NativeModule " + name);
    }
  }
  let main;
  let request;
  let importedMain = false;
  let resolvedEntryURL;
  ctx.setResolvedEntry = (filename, url) => {
    entry = filename;
    resolvedEntryURL = url;
  };
  let isPreloading = false;
  Object.defineProperty(Module.prototype, "isPreloading", {get: () => isPreloading});

  // @ref LLP 0019.003#6-source-loader — hooks may replace the source or
  // delegate back to the precompiled initializer. Never run both by default.
  const extensions = Module._extensions = Object.create(null);
  const delegated = new WeakMap();
  const hookText = new WeakMap();
  function compile(content, filename) {
    if (typeof content !== "string" || typeof filename !== "string") throw new TypeError("Expected source and filename");
    if (!compileEval) throw Object.assign(new Error("Compiling CommonJS text requires a source file"),
      {code:"ERR_NOT_IMPLEMENTED"});
    // The wrapper is a script expression. Start with an empty lexical
    // environment so nested eval sees its bindings, never the loader's.
    const body = ctx.customWrapper ? content : content.replace(/^\uFEFF/, "").replace(/^#![^\r\n]*/, "");
    const evaluate = compileEval(Module.wrap(body),[],false,filename);
    const wrapper = Reflect.apply(evaluate,globalThis,[[Object.create(null),filename,link]]);
    const exports = this.exports;
    return Reflect.apply(wrapper,exports,[exports,bindRequire(this,true),this,filename,pathDirname(filename)]);
  }
  Module.prototype._compile = compile;
  function javascript(mod, filename) {
    const init = delegated.get(mod);
    if (init && mod.filename === filename && mod._compile === compile && !ctx.customWrapper) return init(mod);
    const source = init && mod.filename === filename ? hookText.get(init) : undefined;
    return mod._compile(source ?? (restricted ? nativeLoad(filename, "", "source") : readFileSync(filename, "utf8")), filename);
  }
  function json(mod, filename) {
    const init = delegated.get(mod);
    if (init) return init(mod);
    const text = readFileSync(filename, "utf8").replace(/^\uFEFF/, "");
    try { mod.exports = parseJSON(text); }
    catch (err) {
      err.message = filename + ": " + err.message;
      throw err;
    }
  }
  const parseJSON = JSON.parse;
  extensions[".js"] = javascript;
  ctx.hasCustomLoader = file => {
    const loader = extensions[loaderExtension(file)];
    return loader && loader !== javascript && loader !== json;
  };
  extensions[".json"] = json;
  if (loadAddon) {
    if (!restricted) Object.defineProperty(proc.versions, "napi", {value:"10", enumerable:true, configurable:true});
    extensions[".node"] = (mod, path) => proc.dlopen(mod, path);
  }

  // @ref LLP 0019.003#6-source-loader — an explicit load uses the caller's
  // module object. Only require() owns cache insertion and rollback.
  function moduleLoad(filename) {
    if (this.loaded) throw Object.assign(new Error("Module is already loaded"),{code:"ERR_INTERNAL_ASSERTION"});
    this.filename = filename;
    this.paths ??= searchPaths(pathDirname(filename));
    const loader = extensions[loaderExtension(filename)];
    loader(this,filename);
    this.loaded = true;
  }
  Module.prototype.load = moduleLoad;

  // @ref LLP 0019.003#61-native-addons — cache and roll back .node files just like other CJS modules.
  // @ref LLP 0019.003#61-native-addons — keep the public prototype even
  // when a preload replaces the Date constructor with a test clock.
  const datePrototype = loadAddon && Date.prototype;
  const nativeAsync = ctx.nativeAsync;
  delete ctx.nativeAsync;
  if (loadAddon) proc.dlopen = function dlopen(mod, filename, flags) {
    if (flags !== undefined) throw Object.assign(new Error("Custom dlopen flags are unavailable"), {code:"ERR_NOT_IMPLEMENTED"});
    mod.exports = loadAddon(filename, mod.exports, datePrototype, nativeAsync);
  };

  const initialPaths = Module._nodeModulePaths;
  const searchPaths = dir => Module._nodeModulePaths(dir);

  function requireStack(parent) {
    const stack = [];
    const seen = new Set();
    for (let mod = parent; mod && !seen.has(mod); mod = ctx.moduleParents.get(mod)) {
      seen.add(mod);
      stack.push(mod.filename || mod.id);
    }
    return stack;
  }

  function missing(spec, parent) {
    const stack = requireStack(parent);
    const reason = "Cannot find module '" + spec + "'";
    const err = new Error(stack.length ? reason + "\nRequire stack:\n- " + stack.join("\n- ") : reason);
    err.code = "MODULE_NOT_FOUND";
    err.requireStack = stack;
    return err;
  }

  // @ref LLP 0019.003#6-source-loader — NODE_PATH and the legacy
  // installation directories belong only to the CommonJS file loader.
  // Expose a copy so editing globalPaths does not change resolution.
  let globals;
  function initPaths() {
    const env = restricted ? {} : proc.env;
    const windows = proc.platform === "win32";
    const home = windows ? env.USERPROFILE : env.HOME;
    const roots = env.NODE_PATH;
    globals = roots ? roots.split(delimiter).filter(Boolean) : [];
    if (home) globals.push(pathResolve(home,".node_modules"),pathResolve(home,".node_libraries"));
    globals.push(pathResolve(pathDirname(proc.execPath),windows ? "lib/node" : "../lib/node"));
    Module.globalPaths = globals.slice();
  }
  Module._initPaths = initPaths;
  initPaths();
  const relative = spec => spec === "." || spec === ".." ||
    spec.startsWith("./") || spec.startsWith("../") ||
    (sep === "\\" && (spec.startsWith(".\\") || spec.startsWith("..\\")));
  function lookupPaths(spec,parent) {
    if (Module.isBuiltin(spec)) return null;
    if (relative(spec)) return [parent?.id && parent.filename ? pathDirname(parent.filename) : "."];
    return Array.isArray(parent?.paths) ? parent.paths.concat(globals) : globals.slice();
  }
  Module._resolveLookupPaths = lookupPaths;

  // A suffix can contain several dots. Skip the leading dot in a hidden
  // filename, and choose the longest registered suffix before falling back.
  function loaderExtension(file) {
    let dot = file.indexOf(".",Math.max(file.lastIndexOf("/"),file.lastIndexOf(sep)) + 2);
    while (dot !== -1) {
      const ext = file.slice(dot);
      if (extensions[ext]) return ext;
      dot = file.indexOf(".",dot + 1);
    }
    return ".js";
  }
  function findPath(spec,dirs,isMain,conditions = undefined,base = undefined) {
    if (!spec) return false;
    const absolute = isAbsolute(spec);
    if (!absolute && !dirs?.length) return false;
    const exts = Object.keys(extensions).filter(ext => ext !== ".js" && ext !== ".json" && ext !== ".node");
    const override = conditions == null ? undefined : Array.from(conditions);
    function search(dir,roots) {
      const path = nativeLoad(dir,spec,false,override,extra.length ? extra : undefined,
        requireModule,roots,exts.length ? exts : undefined,typescript,isMain ? preserveMain : preserveSymlinks);
      if (path === null) {
        const name = spec.startsWith("node:") ? spec : "node:" + spec;
        throw Object.assign(new Error("ibex: unsupported Node built-in " + name),{code:"ERR_NOT_IMPLEMENTED"});
      }
      return path;
    }
    if (relative(spec)) {
      for (const dir of dirs) {
        const path = search(pathResolve(dir));
        if (path) return path;
      }
      return false;
    }
    const roots = absolute ? undefined : dirs.map(dir => isAbsolute(dir) ? dir : pathResolve(dir));
    return search(base || proc.cwd(),roots) || false;
  }
  Module._findPath = findPath;
  function resolveFile(spec,parent,paths,conditions,isMain) {
    if (typeof spec !== "string") throw ctx.argumentTypeError("request","string",spec);
    if (Module.isBuiltin(spec)) return spec;
    let dirs;
    if (paths === undefined) dirs = Module._resolveLookupPaths(spec,parent);
    else {
      if (!Array.isArray(paths))
        throw Object.assign(new TypeError("options.paths must be an array"),{code:"ERR_INVALID_ARG_VALUE"});
      if (relative(spec)) dirs = paths;
      else {
        const found = new Set();
        for (const from of paths) {
          const synthetic = {paths:Module._nodeModulePaths(from)};
          for (const dir of Module._resolveLookupPaths(spec,synthetic)) found.add(dir);
        }
        dirs = Array.from(found);
      }
    }
    const base = parent?.filename ? pathDirname(parent.filename) : parent?.path;
    const result = Module._findPath === findPath
      ? findPath(spec,dirs,isMain,conditions,base)
      : Module._findPath(spec,dirs,isMain,new Set(conditions || [
          "require","node","node-addons",...(requireModule ? ["module-sync"] : []),...extra]));
    if (!result) throw missing(spec,parent);
    return result;
  }
  function resolveFilename(spec,parent,isMain,options) {
    return resolveFile(spec,parent,options?.paths,options?.conditions,isMain);
  }
  Module._resolveFilename = resolveFilename;
  function hooks(parent) {
    return ctx.hookRequire || (ctx.asyncRequires?.has(parent?.filename) && ctx.workerRequire);
  }
  const resolveHook = parent => (spec,forRequire,paths,conditions) =>
    resolveFile(spec,parent,paths,conditions,false);

  // A package can wrap the prototype, the loader, or filename resolution.
  // A call to the saved original must delegate to the next layer exactly once.
  function loadRequest(spec,parent,isMain) {
    if (typeof spec !== "string") throw ctx.argumentTypeError("id","string",spec);
    if (redirects.size && parent) {
      const key = parent.path + "\0" + spec;
      const path = redirects.get(key);
      if (path && Module._cache[path]) return requireFile(path,parent);
      if (path) redirects.delete(key);
    }
    const hook = hooks(parent);
    if (hook && parent) return hook(spec,parent,resolveHook(parent),false);
    const path = spec.startsWith("node:") ? spec : Module._resolveFilename(spec,parent,isMain);
    const builtin = lookup(path);
    if (builtin !== undefined) {
      noteBuiltin(path);
      return !path.startsWith("node:") && Module._cache[path] ? Module._cache[path].exports : builtin;
    }
    if (path.startsWith("node:")) {
      // Preserve the distinction between an uninstalled and an unknown builtin.
      if (load(proc.cwd(),path,false) === null)
        throw Object.assign(new Error("ibex: unsupported Node built-in " + path),{code:"ERR_NOT_IMPLEMENTED"});
      throw Object.assign(new Error("No such built-in module: " + path),{code:"ERR_UNKNOWN_BUILTIN_MODULE"});
    }
    // Remember a newly loaded alias until cache eviction. resolve() still
    // asks the current resolver, even while require() returns that alias.
    if (!parent || Module._cache[path]) return requireFile(path,parent);
    return ctx.requireHookGraph(spec,parent,path);
  }
  Module._load = loadRequest;
  function moduleRequire(spec) {
    if (typeof spec !== "string") throw ctx.argumentTypeError("id","string",spec);
    if (spec === "") throw Object.assign(
      new TypeError("The argument 'id' must be a non-empty string. Received ''"),{code:"ERR_INVALID_ARG_VALUE"});
    return Module._load(spec,this,false);
  }
  Module.prototype.require = moduleRequire;

  const bindings = new WeakMap();
  function bindRequire(parent, delegate = false) {
    function require(spec) {
      if (delegate) return parent.require(spec);
      return Module.prototype.require.call(parent,spec);
    }
    function resolve(spec,options = {}) {
      if (typeof spec !== "string") throw ctx.argumentTypeError("request","string",spec);
      const hook = hooks(parent);
      if (hook) return hook(spec,parent,resolveHook(parent),true,options?.paths);
      return Module._resolveFilename(spec,parent,false,options);
    }
    resolve.paths = spec => {
      if (typeof spec !== "string") throw ctx.argumentTypeError("request","string",spec);
      return Module._resolveLookupPaths(spec,parent);
    };
    require.resolve = resolve;
    require.cache = Module._cache;
    require.extensions = extensions;
    require.main = main;
    if (!delegate) bindings.set(parent,{require,paths:Module._nodeModulePaths === initialPaths && parent.paths?.slice()});
    return require;
  }
  function intercepted(parent,spec) {
    if (Module.prototype.require !== moduleRequire || Module._load !== loadRequest ||
        Module._resolveFilename !== resolveFilename || Module._resolveLookupPaths !== lookupPaths ||
        Module._findPath !== findPath) return true;
    const saved = bindings.get(parent);
    if (!saved || parent.require !== saved.require) return true;
    if (relative(spec) || isAbsolute(spec) || Module.isBuiltin(spec)) return false;
    const before = saved.paths, now = parent.paths;
    if (!before || before.length !== now?.length) return true;
    for (let i=0; i<before.length; i++) if (before[i] !== now[i]) return true;
    return false;
  }

  ctx.requireURLs = new WeakMap();
  Module.createRequire = function createRequire(base) {
    let name = base;
    if (base instanceof URL || (typeof base === "string" && base.startsWith("file:"))) {
      try { name = fileURLToPath(base); } catch { name = null; }
    }
    if (typeof name !== "string" || !isAbsolute(name)) {
      const err = new TypeError("The argument 'filename' must be a file URL object, file URL string, or absolute path string. Received " +
        modules["node:util"].inspect(base));
      err.code = "ERR_INVALID_ARG_VALUE";
      throw err;
    }
    const filename = name.endsWith("/") || name.endsWith(sep) ? name + "noop.js" : name;
    const parent = new Module(filename);
    if (name !== base) ctx.requireURLs.set(parent, String(base));
    parent.filename = filename;
    parent.paths = searchPaths(parent.path);
    return bindRequire(parent);
  };

  // Only CommonJS and JSON may be replaced with cached CommonJS slots
  // by a newly compiled graph. ESM needs its original live namespace.
  function cachedFiles() {
    return Object.keys(Module._cache).filter(key => !esm.has(key)).concat(Object.keys(pending));
  }

  function requireGraph(path, parent, rows) {
    // The nested bootstrap runs synchronously. Only its entry inherits this parent.
    const previous = request;
    request = { path, parent };
    try {
      const ns = rows ? load(path, [], rows) : load(path, cachedFiles());
      if (Module._cache[path]) return Module._cache[path].exports;
      const linked = esm.get(path);
      return linked ? requireExports(linked) : ns;
    } finally {
      request = previous;
    }
  }

  // @ref LLP 0019.003#6-source-loader — retain the identity of partial
  // exports. Only missing lookups reach this temporary prototype.
  const isProxy = modules["node:util/types"].isProxy;
  const partial = new WeakSet();
  let circularPrototype;
  function missingExport(target,key) {
    if (key !== "__esModule" && !(key in target))
      proc.emitWarning("Accessing non-existent property '" + String(key) +
        "' of module exports inside circular dependency");
  }
  function partialExports(value) {
    if (value && typeof value === "object" && !isProxy(value) &&
        Object.getPrototypeOf(value) === Object.prototype && Object.isExtensible(value) &&
        !value.__esModule) {
      circularPrototype ??= new Proxy({}, {
        get(target,key,receiver) {
          missingExport(target,key);
          return Reflect.get(target,key,receiver);
        },
        getOwnPropertyDescriptor(target,key) {
          missingExport(target,key);
          return Reflect.getOwnPropertyDescriptor(target,key);
        },
      });
      Object.setPrototypeOf(value,circularPrototype);
      partial.add(value);
    }
    return value;
  }

  function requireFile(path, parent, linkedESM = false) {
    let record = esm.get(path);
    if (record?.evaluating) throw requireCycle(record, parent);
    const cached = Module._cache[path];
    if (cached) {
      if (parent && !parent.children.includes(cached)) parent.children.push(cached);
      return cached.loaded === false && !record ? partialExports(cached.exports) : cached.exports;
    }
    // @ref LLP 0019.003#6-source-loader — a hook can give a CommonJS file
    // ES module syntax. After eviction, determine its format again without
    // losing the live ES namespace that import() may still need.
    if (record?.hooked && !linkedESM) record = undefined;
    if (record) checkRequire(path, record.async, parent);
    const init = pending[path];
    const ext = modules["node:path"].extname(path);
    const loader = extensions[loaderExtension(path)];
    const script = !ext || ext === ".js" || ext === ".cjs" || ext === ".mjs" ||
      (loader === javascript && ctx.isTypeScriptFile(path));
    const direct = ext === ".json" || (ext === ".node" ? loadAddon : !script && loader !== javascript);
    if (!record && !init && !direct) {
      if (!script) {
        const err = new Error("Unsupported runtime module: " + path);
        err.code = "ERR_NOT_IMPLEMENTED";
        throw err;
      }
      return requireGraph(path, parent);
    }
    delete pending[path];
    const mod = new Module(path, parent);
    if (!record && path === entry && !main) {
      main = mod;
      if (!importedMain) {
        mod.id = ".";
        proc.mainModule = mod;
      }
    }
    Module._cache[path] = mod;
    try {
      mod.filename = path;
      if (!isAbsolute(path)) ctx.requireURLs.set(mod, path);
      mod.paths = searchPaths(mod.path);
      Object.defineProperty(mod, "require", { value: bindRequire(mod), writable: true, configurable: true });
      if (record) {
        record.evaluate(mod);
        mod.exports = requireExports(record);
        mod.loaded = true;
      } else if (init && mod.load === moduleLoad &&
          (loader === javascript && mod._compile === compile && !ctx.customWrapper || loader === json)) {
        init(mod);
        mod.loaded = true;
      } else {
        if (init) delegated.set(mod, init);
        try { mod.load(path); }
        finally { if (init) delegated.delete(mod); }
      }
      const exports = mod.exports;
      if (circularPrototype && partial.delete(exports) && Object.getPrototypeOf(exports) === circularPrototype)
        Object.setPrototypeOf(exports,Object.prototype);
      return exports;
    } catch (err) {
      delete Module._cache[path];
      if (parent) {
        const index = parent.children.indexOf(mod);
        if (index !== -1) parent.children.splice(index, 1);
      }
      throw err;
    }
  }

  // An ESM evaluation and its namespace survive require.cache eviction.
  // Keep the original graph's promise state machine for modules with top-level await.
  const esm = new Map();
  let evaluating;
  const namespaces = new Map();
  const imports = new Map();
  const importResolutions = new Map();
  const jsonResolutions = new Map();
  function resolutionCache(attrs) {
    const keys = attrs && Object.keys(attrs);
    if (!keys?.length) return importResolutions;
    if (keys.length === 1 && keys[0] === "type" && attrs.type === "json") return jsonResolutions;
  }
  function rememberImport(cache,base,spec,path) {
    let resolved = cache.get(base);
    if (!resolved) cache.set(base,resolved = new Map());
    resolved.set(spec,path);
  }
  const immediate = globalThis.setImmediate;
  const nextTurn = () => new Promise(resolve => immediate(resolve));

  // @ref LLP 0019.003#6-source-loader — require has its own view of default
  // exports. Keep the original namespace intact for static and dynamic import.
  function requireExports(record) {
    const ns = record.ns;
    if (Object.hasOwn(ns, "module.exports")) return ns["module.exports"];
    if (!Object.hasOwn(ns, "default") || Object.hasOwn(ns, "__esModule")) return ns;
    // The facade belongs to the require.cache entry. Evicting that
    // entry creates a new view of the same evaluated ES module.
    const facade = Object.create(null);
    Object.defineProperty(facade, Symbol.toStringTag, {value:"Module"});
    Object.defineProperty(facade, "__esModule", {value:true, enumerable:true});
    for (const key of Object.keys(ns))
      Object.defineProperty(facade, key, {get: () => ns[key], enumerable:true});
    ctx.moduleNamespaces.add(facade);
    return Object.preventExtensions(facade);
  }
  let tracedRequire = false;
  function checkRequire(path, async, parent) {
    if (!requireModule) {
      const from = parent?.filename ? " from " + parent.filename : "";
      throw Object.assign(new Error("require() of ES Module " + path + from +
        " not supported. Use import() instead."), {code:"ERR_REQUIRE_ESM"});
    }
    if (ctx.traceRequireModule && !tracedRequire && parent &&
        (ctx.traceRequireModule === "all" || !/(?:^|[\\/])node_modules[\\/]/.test(parent.filename))) {
      tracedRequire = true;
      const caller = parent.id === "internal/preload" ? "--require" : "CommonJS module " + parent.filename;
      proc.emitWarning(caller + " is loading ES Module " + path + " using require().\n" +
        "Support for loading ES Module in require() is an experimental feature and might change at any time",
        "ExperimentalWarning",checkRequire);
    }
    if (!async) return;
    const stack = requireStack(parent);
    const err = new Error("require() cannot be used on an ESM graph with top-level await. " +
      "Use import() instead. To see where the top-level await comes from, use --experimental-print-required-tla." +
      "\nRequired module: " + path +
      (stack.length ? "\nRequire stack:\n- " + stack.join("\n- ") : ""));
    err.code = "ERR_REQUIRE_ASYNC_MODULE";
    throw Object.defineProperty(err, "requireStack", {value:stack, writable:true, configurable:true});
  }

  // @ref LLP 0019.003#6-source-loader — only a synchronous require
  // starts a new evaluation group. Ordinary ESM cycles stay in the
  // compiler's state machine and ordinary CJS cycles see partial exports.
  function cycle(message, from) {
    return Object.assign(new Error(message + " in a cycle." + (from ? " (from " + from + ")" : "")),
      {code:"ERR_REQUIRE_CYCLE_MODULE"});
  }
  function requireCycle(record, parent) {
    return cycle("Cannot require() ES Module " + record.key, record.caller || parent?.filename);
  }
  function importCycle(path, commonJS) {
    const from = evaluating.key;
    const relative = modules["node:path"].relative(pathDirname(from), path);
    const spec = relative.startsWith("../") ? relative : "./" + relative;
    return cycle("Cannot import " + (commonJS ? "CommonJS " : "") + "Module " + spec, from);
  }

  // @ref LLP 0019.003#6-source-loader — CJS re-exports add names even
  // when their branch never ran. Walk the compiled edges without loading
  // another file or reading getters during an ordinary require.
  const cjsNames = new Map();
  function exportNames(path, value) {
    const names = new Set(["default","module.exports"]);
    const pending = new Set([path]);
    for (const file of pending) {
      const row = cjsNames.get(file);
      if (!row) continue;
      for (const item of row) {
        if (typeof item === "string") names.add(item);
        else pending.add(item.path);
      }
    }
    if (value != null && (typeof value === "object" || typeof value === "function")) {
      for (const key of Object.keys(value)) if (key.isWellFormed()) names.add(key);
    }
    return Array.from(names).sort();
  }

  function namespace(path, value, ns) {
    if (namespaces.has(path)) return namespaces.get(path);
    if (!ns) ns = Object.create(null);
    ctx.moduleNamespaces.add(ns);
    if (!Object.isFrozen(ns)) {
      Object.defineProperty(ns, Symbol.toStringTag, {value:"Module"});
      if (path.endsWith(".json")) ns.default = value;
      else {
        for (const key of exportNames(path, value)) {
          let item;
          if (key === "default" || key === "module.exports") item = value;
          else if (value != null && Object.hasOwn(value, key)) {
            // A failing accessor leaves this name undefined. The default
            // export still exposes the original object and its getter.
            try { item = value[key]; } catch {}
          }
          ns[key] = item;
        }
      }
      Object.freeze(ns);
    }
    namespaces.set(path, ns);
    return ns;
  }

  // @ref LLP 0019.003#45-worker-threads — capture the original flags before
  // any user code can change process.execArgv. Workers can override the list.
  function parsePreloads(flags, environment = false, workerOverride = false) {
    const requires = [], loaders = [], imports = [], conditions = [], files = [];
    let heapMiB = 0, reports, exposeGC = false;
    let preserveSymlinks = !restricted && proc.env.NODE_PRESERVE_SYMLINKS === "1";
    let preserveMain = !restricted && proc.env.NODE_PRESERVE_SYMLINKS_MAIN === "1";
    let sourceMaps = false, requireModule = true, typescript = true, updateSnapshots = false;
    for (let i = 0; i < flags.length; i++) {
      const flag = flags[i];
      if (flag.startsWith("--report-") || flag.startsWith("--no-report-")) {
        const end = ctx.reportOption?.(flags,i,false);
        if (end >= i) { i = end; continue; }
      }
      if (flag === "--experimental-import-meta-resolve") continue;
      if (!workerOverride && (flag.endsWith("-gc") || flag.endsWith("_gc"))) {
        const name = flag.replaceAll("_","-");
        if (name === "--expose-gc" || name === "--no-expose-gc" || (!environment && name === "--noexpose-gc")) {
          exposeGC = name === "--expose-gc";
          continue;
        }
      }
      if (flag === "--preserve-symlinks" || flag === "--no-preserve-symlinks") {
        preserveSymlinks = flag === "--preserve-symlinks";
        continue;
      }
      if (flag === "--preserve-symlinks-main" || flag === "--no-preserve-symlinks-main") {
        preserveMain = flag === "--preserve-symlinks-main";
        continue;
      }
      const warning = ctx.warningOption(flags,i,false);
      if (warning >= i) { i = warning; continue; }
      if (flag === "--test-update-snapshots" && !environment) {
        updateSnapshots = true;
        continue;
      }
      if (/^--(no-)?(experimental-)?strip-types$/.test(flag)) {
        typescript = !flag.startsWith("--no-");
        continue;
      }
      const sync = ctx.requireModuleFlag(flag);
      if (sync !== undefined) { requireModule = sync; continue; }
      if (flag === "--enable-source-maps" || flag === "--no-enable-source-maps") {
        sourceMaps = flag === "--enable-source-maps";
        continue;
      }
      const eq = flag.indexOf("=");
      const name = eq < 0 ? flag : flag.slice(0, eq);
      if (name === "--test-force-exit" || name === "--test-only" || name === "--test-randomize") {
        reports ??= {names:[],paths:[]};
        reports[name === "--test-force-exit" ? "forceExit" : name === "--test-only" ? "only" : "randomize"] = true;
        continue;
      }
      if (name === "--test-reporter" || name === "--test-reporter-destination" || name === "--test-random-seed") {
        const value = eq < 0 ? flags[++i] : flag.slice(eq+1);
        if (!value) throw new Error(name+" requires an argument");
        reports ??= {names:[],paths:[]};
        if (name === "--test-random-seed") reports.randomSeed = Number(value);
        else (name === "--test-reporter" ? reports.names : reports.paths).push(value);
        continue;
      }
      if (!workerOverride && (name === "--max-old-space-size" || name === "--max_old_space_size")) {
        const value = flag.slice(eq + 1);
        if (!/^\d+$/.test(value) || Number(value) >= 2 ** 64) throw new Error("bad option: " + flag);
        heapMiB = Number(value);
        continue;
      }
      if (!environment && (name === "--env-file" || name === "--env-file-if-exists")) {
        const path = eq < 0 ? flags[++i] : flag.slice(eq+1);
        if (path === undefined) throw Object.assign(new Error(name + " requires an argument"),
          {code:"ERR_WORKER_INVALID_EXEC_ARGV"});
        files.push({path,optional:name === "--env-file-if-exists"});
        continue;
      }
      if (name === "--unhandled-rejections") {
        const mode = eq < 0 ? flags[++i] : flag.slice(eq + 1);
        if (["throw","strict","warn","warn-with-error-code","none"].includes(mode)) continue;
        throw Object.assign(new Error("Invalid rejection mode: " + mode),{code:"ERR_WORKER_INVALID_EXEC_ARGV"});
      }
      const condition = name === "--conditions" || name === "-C";
      const loader = name === "--loader" || name === "--experimental-loader";
      const valid = loader || condition || name === "--require" || name === "--import" || (name === "-r" && eq < 0);
      const spec = eq < 0 ? flags[++i] : flag.slice(eq + 1);
      if (!valid || !spec || (eq < 0 && spec.startsWith("-"))) {
        if (environment) throw new Error(name + " is unsupported in NODE_OPTIONS");
        const detail = valid ? flag + " requires an argument" : flag;
        throw Object.assign(new Error("Initiated Worker with invalid execArgv flags: " + detail),
          {code:"ERR_WORKER_INVALID_EXEC_ARGV"});
      }
      if (loader) loaders.push(spec);
      else if (condition) conditions.push(spec);
      else if (name === "--import") imports.push(spec);
      else requires.push(spec);
    }
    return {requires, loaders, imports, conditions, sourceMaps, requireModule, typescript, files,
      heapMiB, reports, exposeGC, updateSnapshots, preserveSymlinks, preserveMain};
  }

  // @ref LLP 0019.003#6-source-loader — split NODE_OPTIONS before
  // combining it with explicit CLI options. There is no shell expansion.
  function optionWords(text) {
    const words = [];
    let quoted = false, word = "";
    for (let i = 0; i < text.length; i++) {
      const ch = text[i];
      if (ch === '"') quoted = !quoted;
      else if (ch === "\\" && quoted) {
        if (++i === text.length) throw new Error("invalid escape in NODE_OPTIONS");
        word += text[i];
      } else if (ch === " " && !quoted) {
        if (word) words.push(word);
        word = "";
      } else word += ch;
    }
    if (quoted) throw new Error("unterminated string in NODE_OPTIONS");
    if (word) words.push(word);
    return words;
  }
  function readDefaults(files) {
    const entries = Object.create(null);
    for (const {path,optional} of files) {
      try { Object.assign(entries,ctx.readEnvFile(path)); }
      catch (err) {
        if (err.code !== "ENOENT") throw err;
        if (!optional) throw new Error(path + ": not found");
        proc.stderr.write(path + " not found. Continuing without it.\n");
      }
    }
    return entries;
  }
  const worker = modules["node:worker_threads"]?.isMainThread === false;
  function environmentOptions(files) {
    // @ref LLP 0019.003#45-worker-threads — a worker parses options
    // from its own environment and inherits the original file contents.
    const before = restricted ? undefined : proc.env.NODE_OPTIONS;
    if (files.length && !worker) ctx.envDefaults = readDefaults(files);
    if (ctx.envDefaults) ctx.applyStartupEnv(ctx.envDefaults);
    if (restricted) return [];
    const options = restricted ? [] : optionWords((worker ? before : proc.env.NODE_OPTIONS) ?? "");
    // Validate separately so a missing argument cannot consume a CLI flag.
    if (options.length) parsePreloads(options,true);
    return options;
  }
  const inherited = ctx.loaderFlags ?? preloads ?? proc.execArgv;
  let startup = parsePreloads(inherited);
  let flags = inherited;
  if (ctx.standalone && !ctx.loaderPort) {
    try {
      const options = environmentOptions(startup.files);
      if (options.length || startup.files.length) {
        flags = options.concat(inherited);
        startup = parsePreloads(flags);
      }
    } catch (err) {
      if (worker) throw err;
      proc.stderr.write("ibex: " + err.message + "\n");
      proc.exit(9);
    }
  }
  // @ref LLP 0019.003#6-source-loader — initialize after --env-file and
  // before any preload. Workers consult their own process.env.
  const compileCacheStatus = Object.freeze({__proto__:null,FAILED:0,ENABLED:1,ALREADY_ENABLED:2,DISABLED:3});
  Module.constants = Object.freeze({__proto__:null,compileCacheStatus});
  let cacheDirectory;
  const debugCache = !restricted && /(?:^|[, ])COMPILE_CACHE(?:$|[, ])/i.test(proc.env.NODE_DEBUG_NATIVE ?? "");
  Module.getCompileCacheDir = function getCompileCacheDir() { return cacheDirectory; };
  Module.flushCompileCache = function flushCompileCache() {
    nativeCache();
    if (debugCache) proc.stderr.write("COMPILE_CACHE: module.flushCompileCache() finished\n");
  };
  Module.enableCompileCache = function enableCompileCache(options) {
    let directory = options;
    let portable;
    if (typeof options === "object" && options !== null) ({directory,portable} = options);
    if (portable === undefined) portable = proc.env.NODE_COMPILE_CACHE_PORTABLE === "1";
    if (directory === undefined)
      directory = proc.env.NODE_COMPILE_CACHE || pathResolve(modules["node:os"].tmpdir(),"node-compile-cache");
    if (typeof directory !== "string")
      throw Object.assign(new TypeError("cacheDir should be a string"),{code:"ERR_INVALID_ARG_TYPE"});
    if (proc.env.NODE_DISABLE_COMPILE_CACHE !== undefined) {
      const message = "Disabled by NODE_DISABLE_COMPILE_CACHE";
      if (debugCache) proc.stderr.write("COMPILE_CACHE: " + message + "\n");
      return {status:compileCacheStatus.DISABLED,message};
    }
    if (cacheDirectory) return {status:compileCacheStatus.ALREADY_ENABLED,directory:cacheDirectory};
    try {
      directory = pathResolve(directory);
      cacheDirectory = nativeCache(directory,debugCache,portable === true);
      return {status:compileCacheStatus.ENABLED,directory};
    } catch (err) {
      return {status:compileCacheStatus.FAILED,message:err.message};
    }
  };
  if (!restricted && proc.env.NODE_COMPILE_CACHE) Module.enableCompileCache();
  const allowResolveParent = flags.includes("--experimental-import-meta-resolve");
  ctx.workerExecArgv = flags => {
    if (flags == null) return {execArgv:inherited.slice(),defaults:ctx.envDefaults};
    if (!Array.isArray(flags))
      throw Object.assign(new TypeError("Worker execArgv must be an array"), {code:"ERR_INVALID_ARG_TYPE"});
    const result = flags.map(String);
    const parsed = parsePreloads(result,false,true);
    return {execArgv:result,defaults:parsed.files.length ? ctx.envDefaults : undefined};
  };
  handle.runtimeFlags(flags, ctx.loaderPort ? proc.execArgv : inherited);
  if (!worker) ctx.exposeGC = startup.exposeGC;
  if (ctx.exposeGC) {
    collect();
    ctx.installGC(collect,setImmediate);
  }
  ctx.updateSnapshots = startup.updateSnapshots;
  if (startup.reports) ctx.directReports = {...startup.reports,load:loadReporter};
  const heapMiB = startup.heapMiB;
  if (command || testArgv) {
    const explicit = testArgv ?? command.execArgv;
    proc.execArgv = explicit;
    if (command) proc._eval = command.source;
    ctx.forkExecArgv = () => proc.execArgv === explicit ? inherited : proc.execArgv;
  }
  const {requireModule, typescript, preserveSymlinks, preserveMain} = startup;
  ctx.resolveHookPath = (dir, spec, esm, conditions, main) =>
    nativeLoad(dir,spec,esm,conditions,undefined,requireModule,undefined,undefined,typescript,
      main ? preserveMain : preserveSymlinks);
  proc.features = Object.freeze({...proc.features,require_module:requireModule,typescript:typescript && "transform"});
  if (startup.sourceMaps) proc.setSourceMapsEnabled(true);
  const extra = ctx.extraConditions = Object.freeze(startup.conditions);
  // @ref LLP 0019.003#6-source-loader — the internal worker shares the
  // effective options, but only replays CommonJS preloads, once, on its
  // first registration. It must never start another loader or run the app.
  if (ctx.loaderPort) {
    const {requires} = startup;
    ctx.preloadLoader = () => runRequires(requires, proc.cwd());
    startup = undefined;
  } else {
    if (ctx.loaderWorker) ctx.loaderFlags = flags.slice();
    // A file worker normally enters via its precompiled main, which
    // would bypass an environment-enabled cache for the first graph.
    if (!(worker && cacheDirectory) && requireModule && !preserveSymlinks && !preserveMain &&
        !startup.requires.length && !startup.imports.length &&
        !startup.loaders.length && !extra.length) startup = undefined;
  }
  let hookSources;
  function load(path,input,mode,override) {
    const previous = hookSources;
    hookSources = undefined;
    // Wrapping must see a hook's replacement, even for a virtual file.
    if (Array.isArray(mode)) {
      hookSources = new Map();
      for (let i = 0; i < mode.length;) {
        const format = mode[i];
        if (format === "commonjs" || format === "detect") hookSources.set(mode[i+1],mode[i+2]);
        i += format === "edge" ? 4 : 3;
      }
    }
    try {
      return nativeLoad(path,input,mode,override,extra.length ? extra : undefined,
        requireModule,undefined,undefined,typescript,preserveSymlinks);
    } finally { hookSources = previous; }
  }

  // @ref LLP 0019.003#6-source-loader — nested loads must never replay flags.
  function runRequires(requires, dir) {
    const parent = new Module("internal/preload");
    parent.path = dir;
    parent.paths = searchPaths(dir);
    const require = bindRequire(parent);
    const previous = isPreloading;
    isPreloading = true;
    try { for (const spec of requires) require(spec); }
    finally { isPreloading = previous; }
    return require;
  }
  Module._preloadModules = function _preloadModules(specifiers) {
    if (Array.isArray(specifiers) && specifiers.length) runRequires(specifiers, proc.cwd());
  };

  // @ref LLP 0019.003#6-source-loader — launchers register extensions and
  // replace argv before handing off to the application. Give the extension
  // the original source, before the native compiler can strip its types.
  function hasEntryLoader(file) {
    const ext = modules["node:path"].extname(file);
    return ext !== ".mjs" && ext !== ".mts" && ctx.hasCustomLoader(file);
  }
  // @ref LLP 0019.003#6-source-loader — a command names a path, never
  // an installed package. Look for files before trying directory entries.
  function resolveMain(filename) {
    const path = pathResolve(filename);
    if (restricted) return nativeLoad(path, "", "entry");
    function stat(file) { return statSync(file, {throwIfNoEntry:false}); }
    function withExtension(base) {
      for (const ext of Object.keys(extensions)) {
        const candidate = base + ext;
        if (stat(candidate)?.isFile()) return candidate;
      }
    }
    function directory() {
      const config = pathResolve(path, "package.json");
      let target, declared;
      if (stat(config)?.isFile()) {
        const text = readFileSync(config, "utf8").replace(/^\uFEFF/, "");
        let pkg;
        try { pkg = parseJSON(text); }
        catch {
          throw Object.assign(new Error("Invalid package config " + config + "."),
            {code:"ERR_INVALID_PACKAGE_CONFIG"});
        }
        if (typeof pkg?.main === "string" && pkg.main) {
          declared = pkg.main;
          target = pathResolve(path, declared);
          if (stat(target)?.isFile()) return target;
          const file = withExtension(target) || withExtension(pathResolve(target, "index"));
          if (file) return file;
        }
      }
      const index = withExtension(pathResolve(path, "index"));
      if (target) {
        if (!index) {
          const err = missing(target);
          err.message += '. Please verify that the package.json has a valid "main" entry';
          throw Object.assign(err, {path:config,requestPath:path});
        }
        proc.emitWarning("Invalid 'main' field in '" + config + "' of '" + declared +
          "'. Please either fix that or report it to the module author", "DeprecationWarning", "DEP0128");
      }
      return index;
    }
    const info = stat(path);
    const file = info?.isFile() ? path : withExtension(path) || (info?.isDirectory() && directory());
    if (!file) throw missing(path);
    if (preserveMain) return file;
    const real = realpathSync(file);
    // Windows canonicalization can return a verbatim drive or UNC path.
    return proc.platform === "win32" ? fileURLToPath(ctx.pathToFileURL(real)) : real;
  }
  function executeUserEntryPoint(filename = proc.argv[1]) {
    const file = resolveMain(filename);
    if (Module._cache[file]) return;
    entry = file;
    main = resolvedEntryURL = undefined;
    importedMain = false;
    if (hasEntryLoader(file) && !ctx.hookImport) {
      requireFile(file, null);
      return;
    }
    const result = ctx.hookImport
      ? ctx.hookImport(undefined,ctx.pathToFileURL(file).href,undefined,true)
      : load(file,cachedFiles());
    if (result instanceof Promise) handle.watchEntry(result);
  }
  Module.runMain = executeUserEntryPoint;

  function start({requires, loaders, imports}, evaluate, isESM, virtual = false) {
    const dir = proc.cwd();
    importedMain = imports.length > 0 || loaders.length > 0;
    const finish = importedMain && proc.env.NODE_TEST_CONTEXT === "child-v8"
      ? ctx.beginTestSetup() : undefined;
    const require = runRequires(requires, dir);
    if (!virtual && !importedMain && !ctx.hookImport &&
        (Module.runMain !== executeUserEntryPoint || hasEntryLoader(entry)))
      return Module.runMain(entry);
    if (!importedMain && !isESM) {
      if (ctx.hookRequire && !virtual) return require(entry);
      if (!ctx.hookImport) return evaluate();
    }

    // The CommonJS entry checkpoint happens after evaluation. When the entry
    // will start asynchronously, finish preload ticks before any promise jobs.
    globalThis.__ibex_drain_ticks();
    async function runImports() {
      const base = ctx.pathToFileURL(dir + "/").href;
      if (loaders.length) {
        if (!ctx.registerLoaders) throw new Error("ES module loaders require worker support");
        ctx.registerLoaders(loaders, base);
      }
      if (!imports.length) await nextTurn();
      for (const spec of imports) await link.importFile(base, spec);
      if (ctx.hookImport && !virtual)
        return ctx.hookImport(undefined, ctx.pathToFileURL(entry).href, undefined, true);
      return evaluate();
    }
    // An asynchronous failure must stop startup even with live handles.
    const result = runImports().catch(err => proc.nextTick(() => { throw err; }));
    return finish ? result.finally(finish) : result;
  }

  // @ref LLP 0019.003#6-source-loader — decorate references only when
  // evaluation fails. A catch inside the file sees the original VM error.
  // Keep the cached thrown object and never replace it with a diagnostic.
  const isError = Error.isError;
  function explainReference(error, url, ownAwait) {
    try {
      if (!isError(error) || !(error instanceof ReferenceError)) return;
      const message = Object.getOwnPropertyDescriptor(error, "message")?.value;
      if (typeof message !== "string") return;
      const match = /^(require|exports|module|__filename|__dirname) is not defined$/.exec(message);
      if (!match) return;
      const name = match[1];
      if (ownAwait) {
        const advice = name === "require" ? "replace require() with import." :
          name.startsWith("__") ? "use import.meta." + name.slice(2) + " instead." :
          "use export instead of module.exports/exports.";
        error.message = "Cannot determine intended module format because both '" + name +
          "' and top-level await are present. If the code is intended to be CommonJS, " +
          "wrap await in an async function. If the code is intended to be an ES module, " + advice;
        error.code = "ERR_AMBIGUOUS_MODULE_SYNTAX";
        return;
      }
      error.message = message + " in ES module scope" +
        (name === "require" ? ", you can use import instead" : "");
      const source = ctx.originalModuleURL(url);
      if (!source.startsWith("file:")) return;
      const file = fileURLToPath(source);
      if (!file.endsWith(".js")) return;
      const owner = ctx.packageScope(pathDirname(file));
      if (owner?.config.type === "module")
        error.message += "\nThis file is being treated as an ES module because it has a '.js' file extension and '" +
          owner.path + "' contains \"type\": \"module\". To treat it as a CommonJS script, rename it to use the '.cjs' file extension.";
    } catch {
      // A frozen exception or an unreadable manifest must not mask the throw.
    }
  }

  const {graphFile} = ctx;
  function link(paths, initializers, mods, asyncFlags, hints, resolutions) {
    const count = paths.length;
    const original = mods[count];
    const root = request;
    // A runtime graph with an async entry calls the lazy import helper,
    // which catches exceptions. Reject synchronous loads before registration
    // so an error reaches require() itself and no partial graph survives.
    if (root) {
      for (let id = 0; id < count; id++) {
        if (paths[id]?.startsWith("file:") && graphFile(paths[id]) === root.path)
          checkRequire(root.path, asyncFlags[id], root.parent);
      }
    }
    if (!ctx.hookImport) {
      for (let id = 0; id < count; id++) {
        if (paths[id]?.startsWith("/__ibex_hooks/") && paths[id].endsWith(".mjs"))
          paths[id] = ctx.commonJSPath(paths[id]);
      }
    }
    if (resolutions && !ctx.hookImport) {
      for (let i = 0; i < resolutions.length; i += 3) {
        const base = paths[resolutions[i]], file = paths[resolutions[i+2]];
        if (!base?.startsWith("file:") || !file) continue;
        const path = isAbsolute(file) ? file :
          file.startsWith("file:") && !/[?#]/.test(file) ? graphFile(file) : undefined;
        if (path) rememberImport(path.endsWith(".json") ? jsonResolutions : importResolutions,
          ctx.originalModuleURL(base),resolutions[i+1],path);
      }
    }
    for (const row of hints) {
      const path = paths[row[0]];
      if (Module._cache[path] || pending[path]) continue;
      cjsNames.set(path, row.slice(1).map(x => typeof x === "number" ? {path:paths[x]} : x));
    }
    for (let id = 0; id < count; id++) {
      let path = paths[id];
      if (!path || path.startsWith("__ibex_")) continue;
      // @ref LLP 0019.003#6-source-loader — the URL loader and static
      // graph must use the same slot for a query-qualified import.
      const qualified = path.startsWith("file:") && /[?#]/.test(path);
      if (qualified && graphFile(path).endsWith(".json")) {
        path = paths[id] = ctx.moduleIdentity(path, "json");
      }
      if (path.startsWith("file:") || path.startsWith("data:")) {
        const file = path.startsWith("data:") ? path :
          qualified ? ctx.moduleIdentity(path,"module") : graphFile(path);
        if (file === entry || (command && file === inline)) ctx.esmEntry = true;
        const prefix = "/__ibex_node/";
        const key = file.startsWith(prefix) ? file.slice(prefix.length, -".mjs".length) : file;
        let record = esm.get(key);
        if (record) mods[id] = record.ns;
        else {
          record = { key, async: asyncFlags[id], ns: mods[id], evaluate(required) {
            if (record.evaluating) {
              if (evaluating && evaluating.group !== record.group) throw importCycle(key, false);
              return original(id);
            }
            if (!record.started) {
              record.started = true;
              if (key.startsWith("node:")) noteBuiltin(key);
              ctx.registerSourceMap(key, initializers[id], sourceMapInfo);
            }
            const previous = evaluating;
            record.group = required || previous?.group;
            record.caller = ctx.moduleParents.get(required)?.filename;
            record.evaluating = true;
            evaluating = record;
            try {
              const result = original(id);
              // Observe the original promise once without adding another
              // wait to every static import. A truthy flag means async,
              // 2 marks an await in this file rather than a dependency.
              if (!previous && record.async && !record.observed) {
                record.observed = true;
                result.then(undefined, error => explainReference(error, path, record.async === 2));
              }
              return result;
            } catch (error) {
              if (!previous || required) explainReference(error, path, record.async === 2);
              throw error;
            } finally {
              evaluating = previous;
              record.evaluating = false;
              record.group = record.caller = undefined;
            }
          }};
          ctx.moduleNamespaces.add(record.ns);
          esm.set(key, record);
        }
        paths[id] = record;
        continue;
      }
      if (Module._cache[path] || pending[path]) continue;
      pending[path] = mod => {
        if (path.endsWith(".json")) {
          initializers[id](mods);
          mod.exports = mods[id].default;
        } else {
          mods[count + 2][id] = mod;
          ctx.registerSourceMap(path, initializers[id], sourceMapInfo);
          initializers[id].call(mod.exports, mods);
        }
      };
      if (hookSources?.has(path)) hookText.set(pending[path],hookSources.get(path));
    }

    function run(id, parent, specifier) {
      if (parent && specifier !== undefined &&
          (ctx.hookRequire || intercepted(parent,specifier) || (redirects.size && redirects.has(parent.path + "\0" + specifier))))
        return parent.require(specifier);
      const path = paths[id];
      if (path && typeof path === "object") {
        if (parent) return requireFile(path.key, parent);
        if (command && path.key === inline) command.prepare();
        if (root && !root.entered && path.key === root.path) {
          root.entered = true;
          return requireFile(path.key, root.parent, true);
        }
        return path.evaluate();
      }
      if (!path || path.startsWith("__ibex_")) {
        if (parent && path && path.startsWith("__ibex_node/")) {
          const spec = path.slice("__ibex_node/".length, -".cjs".length);
          if (!spec.startsWith("node:") && Module._cache[spec]) return Module._cache[spec].exports;
          noteBuiltin(spec);
        }
        const result = original(id);
        return parent ? mods[count + 2][id].exports : result;
      }
      if (parent) return requireFile(path, parent);
      if (evaluating && Module._cache[path]?.loaded === false) throw importCycle(path, true);
      if (path === inline) {
        const mod = new Module(command?.id ?? "[worker eval]");
        mod.filename = pathResolve(mod.id);
        mod.paths = searchPaths(pathDirname(mod.filename));
        mod.require = bindRequire(mod);
        Object.assign(globalThis, {module:mod, exports:mod.exports, require:mod.require,
          __filename:mod.id, __dirname:mod.path});
        delete pending[path];
        mods[count + 2][id] = mod;
        command?.prepare();
        initializers[id].call(globalThis,mods);
        if (command?.print) console.log(globalThis.__ibex_print_result);
        return;
      }
      if (path === entry || (root && path === root.path)) {
        requireFile(path, root ? root.parent : null);
        return;
      }
      // A literal import can have a prelinked CommonJS slot from before
      // the hook ran. Computed imports already consult the live ES record.
      const live = esm.get(path);
      if (live?.hooked) {
        mods[id] = live.ns;
        return;
      }
      if (!namespaces.has(path)) {
        const value = requireFile(path, undefined);
        namespace(path, value, mods[id]);
      }
      mods[id] = namespaces.get(path);
      if (!path.endsWith(".json")) mods[count + 2][id] = Module._cache[path] || { exports: mods[id].default };
    }
    if (!startup) return run;
    return function bootstrap(id, parent, specifier) {
      if (!startup) return run(id, parent, specifier);
      const flags = startup;
      startup = undefined;
      return start(flags, () => run(id, parent), typeof paths[id] === "object", !!command);
    };
  }

  // @ref LLP 0019.003#46-test-runner — reuse the application's module
  // cache. A CLI run without isolation can have a CommonJS main file.
  if (!command) ctx.loadTestFile = (file,first) => {
    if (first && !main) entry = file;
    if (!ctx.hookImport && hasEntryLoader(file)) {
      requireFile(file,null);
      return;
    }
    return link.importFile(ctx.pathToFileURL(proc.cwd() + "/").href,ctx.pathToFileURL(file).href);
  };
  function loadReporter(spec) {
    return link.importFile(ctx.pathToFileURL(proc.cwd()+"/").href,spec);
  }
  link.start = () => {
    const flags = startup;
    startup = undefined;
    // @ref LLP 0019.003#46-test-runner — Node prepends the effective
    // loaders to child flags. Only exact spellings are suppressed, so
    // --loader and --experimental-loader= can initialize differently.
    if (testOptions) {
      const normalized = (flags?.loaders ?? []).map(spec=>"--experimental-loader="+spec);
      const seen = new Set(normalized);
      const childArgs = normalized.concat(inherited.filter(arg=>!seen.has(arg)));
      async function preloadImports(dir, specs) {
        const base = ctx.pathToFileURL(dir + "/").href;
        for (const spec of specs) await link.importFile(base,spec);
      }
      handle.watchEntry(ctx.testCLI(testOptions,childArgs,shared => {
        const dir = proc.cwd();
        if (flags?.requires.length) runRequires(flags.requires,dir);
        // The shared runner executes imports but never starts CLI loaders.
        if (shared && flags?.imports.length) return preloadImports(dir,flags.imports);
      },loadReporter));
      return;
    }
    if (workerEntry || command) {
      const {source, forcedModule} = workerEntry || command;
      workerEntry = undefined;
      const evaluate = () => ctx.startInlineProgram(inline, source, dataURL, forcedModule);
      // The startup shim is a script. Keep the program promise attached
      // even though that script discards the value of its last expression.
      handle.watchEntry(flags ? start(flags, evaluate, !!dataURL || forcedModule, true) : evaluate());
      return;
    }
    entry = requested;
    const evaluate = () => {
      entry = resolveMain(entry);
      if (hasEntryLoader(entry) || entry.endsWith(".json")) {
        requireFile(entry, null);
        return;
      }
      if (!typescript && ctx.isTypeScriptFile(entry) && ctx.inModulePackage(entry))
        throw ctx.unknownExtension(entry);
      return load(entry, cachedFiles());
    };
    const result = flags ? start(flags, evaluate, /\.(mjs|mts|ts|tsx)$/.test(entry)) : evaluate();
    if (result instanceof Promise) handle.watchEntry(result);
  };
  // @ref LLP 0019.003#6-source-loader — only existing files acquire
  // real paths. Missing assets and directory URLs retain their spelling.
  const {statSync, realpathSync} = modules["node:fs"];
  function resolvedURL(url) {
    if (url.protocol !== "file:") return url.href;
    if (/%(?:2f|5c)/i.test(url.pathname))
      throw Object.assign(new TypeError("Invalid module path with an encoded separator"),
        {code:"ERR_INVALID_MODULE_SPECIFIER"});
    const file = fileURLToPath(url);
    if (preserveSymlinks || !statSync(file, {throwIfNoEntry:false})?.isFile()) return url.href;
    const result = ctx.pathToFileURL(realpathSync(file));
    result.search = url.search;
    result.hash = url.hash;
    return result.href;
  }
  function unsupportedParent(spec, parent) {
    return Object.assign(new TypeError("Cannot resolve " + spec + " from " + parent),
      {code:"ERR_UNSUPPORTED_RESOLVE_REQUEST"});
  }
  link.importMeta = url => {
    url = ctx.originalModuleURL?.(url) ?? url;
    function resolve(specifier, parent = url) {
      const spec = String(specifier);
      if (!allowResolveParent) parent = url;
      if (parent instanceof URL) parent = parent.href;
      if (typeof parent !== "string")
        throw Object.assign(new TypeError("Expected a parent URL"), {code:"ERR_INVALID_ARG_TYPE"});
      if (ctx.hookResolve) return ctx.hookResolve(spec, parent);
      if (spec.startsWith("node:")) return spec;
      if (lookup(spec) !== undefined) return "node:" + spec;
      if (/^[a-z][a-z\d+.-]*:/i.test(spec)) return resolvedURL(new URL(spec));
      if (/^\.{0,2}\//.test(spec)) {
        let target;
        try { target = new URL(spec, parent); }
        catch { throw unsupportedParent(spec, parent); }
        return resolvedURL(target);
      }
      if (parent.startsWith("data:")) throw unsupportedParent(spec, parent);
      if (!parent.startsWith("file:"))
        throw Object.assign(new TypeError("Invalid URL"), {code:"ERR_INVALID_URL",input:parent});
      const filename = fileURLToPath(parent);
      const dir = filename.endsWith(sep) ? filename : pathDirname(filename);
      // Preserve an asset's exact URL, including a trailing slash, search
      // and fragment. The package entry itself still uses main/index lookup.
      const asset = /^((?:@[^/]+\/)?[^/@.#][^/]*)(\/.*)$/.exec(spec);
      if (asset) {
        const root = load(dir, asset[1], "package");
        if (root) return resolvedURL(new URL("." + asset[2], ctx.pathToFileURL(root + "/")));
      }
      const path = load(dir, spec, true);
      if (path === null) return "node:" + spec;
      if (path === undefined) {
        const err = new Error("Cannot find package '" + spec + "' imported from " + filename);
        err.code = "ERR_MODULE_NOT_FOUND";
        throw err;
      }
      return modules["node:url"].pathToFileURL(path).href;
    }
    const meta = Object.create(null);
    if (url.startsWith("file:")) {
      const filename = fileURLToPath(url);
      const main = command ? command.forcedModule && filename === inline : filename === entry;
      if (command && filename === inline) url = new URL("[eval1]", url).href;
      Object.assign(meta, {dirname:pathDirname(filename), filename, main});
    } else meta.main = url === dataURL || url === resolvedEntryURL;
    // Calling the asynchronous resolve chain synchronously in its own
    // worker would wait for a message that this thread must process.
    if (!ctx.loaderPort) meta.resolve = resolve;
    meta.url = url;
    return meta;
  };

  // @ref LLP 0019.003#6-source-loader — give already scheduled reactions
  // a chance to run before evaluation. Waiting for a timer would report a
  // rejection before a module can attach its top-level await to the promise.
  async function importCheckpoint() { await undefined; }
  link.deferImport = (loader, id, base, spec, options) => importCheckpoint().then(() => {
    if (ctx.hookImport) return ctx.hookImport(base, spec, options);
    // A precompiled initializer alone cannot establish that a new
    // request still resolves after the filesystem changes.
    if (options !== undefined || spec.endsWith(".json") || relative(spec) ||
        spec.startsWith("/") || spec.startsWith("file:"))
      return link.importFile(base, spec, options);
    return loader(id);
  });
  link.importFile = async (base, specifier, options) => {
    const spec = `${specifier}`;
    await importCheckpoint();
    if (ctx.hookImport) return ctx.hookImport(base, spec, options);
    // Qualified file URLs use the same graph and URL identity as data
    // modules. Only the path is used for the physical read.
    if (base.startsWith("data:") ||
        (/^[a-z][a-z\d+.-]*:/i.test(spec) && !spec.startsWith("file:") && !spec.startsWith("node:")) ||
        (/^(?:\.{0,2}\/|file:)/.test(spec) && /[?#]/.test(spec)))
      return ctx.importURL(base, spec, options);
    base = ctx.originalModuleURL(base);
    const builtin = lookup(spec);
    const attrs = options?.with;
    const filename = fileURLToPath(base);
    const dir = filename.endsWith(sep) ? filename : pathDirname(filename);
    let path;
    if (builtin !== undefined) path = spec.startsWith("node:") ? spec : "node:" + spec;
    else {
      // @ref LLP 0019.003#6-source-loader — resolution belongs to a
      // referrer and request. Evaluation belongs to the resolved file.
      // A miss can become a hit after creation. Only the original request
      // keeps working after unlink.
      const cache = resolutionCache(attrs);
      path = cache?.get(base)?.get(spec);
      if (!path) {
        const request = spec.startsWith("file:") ? fileURLToPath(spec) : spec;
        path = load(dir,request,true);
        if (cache && path) rememberImport(cache,base,spec,path);
      }
    }
    if (!path) {
      if (path === undefined && spec.startsWith("node:"))
        throw Object.assign(new Error("No such built-in module: " + spec),{code:"ERR_UNKNOWN_BUILTIN_MODULE"});
      const err = new Error("Cannot find module '" + spec + "' imported from " + base);
      err.code = path === null ? "ERR_NOT_IMPLEMENTED" : "ERR_MODULE_NOT_FOUND";
      throw err;
    }
    if (!typescript && ctx.isTypeScriptFile(path)) throw ctx.unknownExtension(path);
    ctx.validateImportAttributes(path.endsWith(".json"), attrs);
    if (imports.has(path)) return imports.get(path);
    const result = importResolved(path, builtin);
    imports.set(path, result);
    return result;
  };

  async function importResolved(path, builtin) {
    const record = esm.get(path);
    if (record) {
      await record.evaluate();
      return record.ns;
    }
    if (namespaces.has(path)) return namespaces.get(path);
    if (builtin !== undefined) {
      // @ref LLP 0019.003#3-built-in-identity-and-discovery — a computed
      // import can be the first user of this bridge. Link it as the entry
      // of an empty loader graph so later static imports reuse its bindings.
      return load(path, [], []);
    }
    if (Module._cache[path] || pending[path] || path.endsWith(".json")) {
      return namespace(path, requireFile(path, undefined));
    }
    if (!/\.(mjs|js|cjs|ts|mts|cts)$/.test(path)) throw ctx.unknownExtension(path);
    return load(path, cachedFiles());
  }

  function replaceInitializers(rows) {
    // Literal imports may have a precompiled initializer for the original
    // source. Replace only unstarted records, leaving live bindings intact.
    for (let i = 0; i < rows.length;) {
      if (rows[i] === "edge") { i += 4; continue; }
      const key = rows[i+1];
      if (!esm.get(key)?.started) esm.delete(key);
      delete pending[key];
      i += 3;
    }
  }
  ctx.importHookGraph = async (id, rows) => {
    const builtin = id.startsWith("node:") ? lookup(id) : undefined;
    if (id.startsWith("node:") && builtin === undefined)
      throw Object.assign(new Error("No such built-in module: " + id), {code:"ERR_UNKNOWN_BUILTIN_MODULE"});
    if (builtin !== undefined || namespaces.has(id) || esm.get(id)?.started || Module._cache[id])
      return importResolved(id, builtin);
    replaceInitializers(rows);
    return load(id, [], rows);
  };
  ctx.hasLiveESM = id => esm.get(id)?.started;
  // @ref LLP 0019.003#6-source-loader — keep redirects only while their
  // targets are cached. A require cycle can see a partially initialized module.
  ctx.requireHookGraph = (spec, parent, id, prepare) => {
    if (id.startsWith("node:") && !prepare) {
      const builtin = lookup(id);
      if (builtin === undefined)
        throw Object.assign(new Error("No such built-in module: " + id), {code:"ERR_UNKNOWN_BUILTIN_MODULE"});
      noteBuiltin(id);
      return builtin;
    }
    const key = parent.path + "\0" + spec;
    redirects.set(key, id);
    try {
      if (Module._cache[id] || !prepare) return requireFile(id, parent);
      const rows = prepare();
      if (!rows) return requireFile(id, parent);
      replaceInitializers(rows);
      const value = requireGraph(id, parent, rows);
      const record = esm.get(id);
      if (record) record.hooked = true;
      return value;
    } catch (error) {
      redirects.delete(key);
      throw error;
    }
  };

  // @ref LLP 0019.003#6-source-loader — evaluate all arguments exactly
  // once. Only a direct call to the original intrinsic sees local bindings.
  const originalEval = globalThis.eval;
  link.globalArguments = optional => {
    if (!optional && !("arguments" in globalThis)) throw new ReferenceError("arguments is not defined");
    return globalThis.arguments;
  };
  link.directEval = (callee, args, receiver, strict, scope, file, parent) => {
    if (!compileEval || callee !== originalEval) return Reflect.apply(callee, undefined, args);
    if (typeof args[0] !== "string") return args[0];
    Object.setPrototypeOf(scope, parent || null);
    const names = [];
    for (const name in scope) names.push(name);
    const evaluate = compileEval(args[0], names, strict, file);
    return Reflect.apply(evaluate, receiver, [[scope, file, link]]);
  };
  Object.defineProperty(globalThis, "__ibex_link_source", {value: link, configurable: true, writable: true});
  return {start:!!startup || !!workerEntry, heapMiB};
}
