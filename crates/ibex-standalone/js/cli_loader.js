// @ref LLP 0019.003#6-source-loader — one filename cache shared by all graphs in this VM.
export function init(load, entry, loadAddon, preloads, sourceMapInfo) {
  const ctx = globalThis.__ibex_cli_handle._ctx;
  const { modules, pathDirname, pathResolve, fileURLToPath, proc, readFileSync } = ctx;
  const Module = modules["node:module"];
  proc.features = Object.freeze({...proc.features, require_module:true});
  const lookup = proc.getBuiltinModule;
  const cache = Module._cache = Object.create(null);
  // Consume each precompiled initializer once. After eviction a real file may have changed.
  const pending = Object.create(null);
  let main;
  let request;
  let importedMain = false;
  let isPreloading = false;
  Object.defineProperty(Module.prototype, "isPreloading", {get: () => isPreloading});

  // @ref LLP 0019.003#6-source-loader — hooks may replace the source or
  // delegate back to the precompiled initializer. Never run both by default.
  const extensions = Module._extensions = Object.create(null);
  const delegated = new WeakMap();
  function compile(content, filename) {
    if (typeof content !== "string" || typeof filename !== "string") throw new TypeError("Expected source and filename");
    const body = content.replace(/^\uFEFF/, "").replace(/^#![^\r\n]*/, "");
    const wrapper = Function("exports", "require", "module", "__filename", "__dirname", body);
    return wrapper.call(this.exports, this.exports, bindRequire(this), this, filename, pathDirname(filename));
  }
  Module.prototype._compile = compile;
  function javascript(mod, filename) {
    const init = delegated.get(mod);
    if (init && mod.filename === filename && mod._compile === compile) return init(mod);
    return mod._compile(readFileSync(filename, "utf8"), filename);
  }
  function json(mod, filename) {
    const init = delegated.get(mod);
    if (init) return init(mod);
    mod.exports = JSON.parse(readFileSync(filename, "utf8").replace(/^\uFEFF/, ""));
  }
  extensions[".js"] = javascript;
  ctx.hasCustomLoader = ext => !!extensions[ext] && extensions[ext] !== javascript;
  extensions[".json"] = json;
  if (loadAddon) extensions[".node"] = (mod, path) => proc.dlopen(mod, path);

  // @ref LLP 0019.003#61-native-addons — cache and roll back .node files just like other CJS modules.
  if (loadAddon) proc.dlopen = function dlopen(mod, filename, flags) {
    if (flags !== undefined) throw Object.assign(new Error("Custom dlopen flags are unavailable"), {code:"ERR_NOT_IMPLEMENTED"});
    mod.exports = loadAddon(filename, mod.exports);
  };

  function searchPaths(dir) {
    const paths = [];
    for (;;) {
      if (!dir.endsWith("/node_modules")) paths.push(pathResolve(dir, "node_modules"));
      const up = pathDirname(dir);
      if (up === dir) return paths;
      dir = up;
    }
  }

  function requireStack(parent) {
    const stack = [];
    const seen = new Set();
    for (let mod = parent; mod && !seen.has(mod); mod = mod.parent) {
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

  function bindRequire(parent, dir = parent.path) {
    function resolveFile(spec, forRequire) {
      const path = load(dir, spec);
      if (path === null) {
        const name = spec.startsWith("node:") ? spec : "node:" + spec;
        const err = new Error("ibex: unsupported Node built-in " + name);
        err.code = "ERR_NOT_IMPLEMENTED";
        throw err;
      }
      if (forRequire && spec.startsWith("node:")) {
        const err = new Error("No such built-in module: " + spec);
        err.code = "ERR_UNKNOWN_BUILTIN_MODULE";
        throw err;
      }
      if (path === undefined) throw missing(spec, parent);
      return path;
    }
    function resolve(spec) {
      return lookup(spec) !== undefined ? spec : resolveFile(spec, false);
    }
    resolve.paths = spec => {
      if (lookup(spec) !== undefined) return null;
      return spec.startsWith("./") || spec.startsWith("../") ? [dir] : parent.paths.slice();
    };
    function require(spec) {
      const builtin = lookup(spec);
      if (builtin !== undefined) {
        return !spec.startsWith("node:") && cache[spec] ? cache[spec].exports : builtin;
      }
      if (spec === "") {
        const err = new TypeError("The argument 'id' must be a non-empty string");
        err.code = "ERR_INVALID_ARG_VALUE";
        throw err;
      }
      return requireFile(resolveFile(spec, true), parent);
    }
    require.resolve = resolve;
    require.cache = cache;
    require.extensions = extensions;
    require.main = main;
    return require;
  }

  Module.createRequire = function createRequire(base) {
    let name = base;
    if (base instanceof URL || (typeof base === "string" && base.startsWith("file:"))) {
      try { name = fileURLToPath(base); } catch { name = null; }
    }
    if (typeof name !== "string" || !name.startsWith("/")) {
      const err = new TypeError("The argument 'filename' must be a file URL object, file URL string, or absolute path string. Received " +
        modules["node:util"].inspect(base));
      err.code = "ERR_INVALID_ARG_VALUE";
      throw err;
    }
    const filename = name.endsWith("/") ? name + "noop.js" : name;
    const parent = new Module(filename);
    parent.filename = filename;
    parent.paths = searchPaths(parent.path);
    return bindRequire(parent);
  };

  function requireFile(path, parent) {
    const cached = cache[path];
    if (cached) {
      if (parent && !parent.children.includes(cached)) parent.children.push(cached);
      return cached.exports;
    }
    const record = esm.get(path);
    if (record) return requireESM(record, parent);
    const init = pending[path];
    const dot = path.lastIndexOf(".");
    const ext = dot > path.lastIndexOf("/") ? path.slice(dot) : "";
    const loader = extensions[ext] || extensions[".js"];
    const script = ext === ".js" || ext === ".cjs" || ext === ".mjs";
    const direct = ext === ".json" || (ext === ".node" ? loadAddon : !script && loader !== javascript);
    if (!init && !direct) {
      if (!script) {
        const err = new Error("Unsupported runtime module: " + path);
        err.code = "ERR_NOT_IMPLEMENTED";
        throw err;
      }
      // The nested bootstrap runs synchronously. Only its entry inherits this parent.
      const previous = request;
      request = { path, parent };
      try {
        const ns = load(path, Object.keys(cache).concat(Object.keys(pending)));
        if (cache[path]) return cache[path].exports;
        const linked = esm.get(path);
        return linked ? requireExports(linked) : ns;
      } finally {
        request = previous;
      }
    }
    delete pending[path];
    const mod = new Module(path, parent);
    if (path === entry && !main) {
      main = mod;
      if (!importedMain) mod.id = ".";
    }
    cache[path] = mod;
    try {
      mod.filename = path;
      mod.paths = searchPaths(mod.path);
      Object.defineProperty(mod, "require", { value: bindRequire(mod), writable: true, configurable: true });
      if (init && (loader === javascript && mod._compile === compile || loader === json)) init(mod);
      else {
        if (init) delegated.set(mod, init);
        try { loader(mod, path); }
        finally { if (init) delegated.delete(mod); }
      }
      mod.loaded = true;
      return mod.exports;
    } catch (err) {
      delete cache[path];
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
  const namespaces = new Map();
  const imports = new Map();
  const immediate = globalThis.setImmediate;
  const nextTurn = () => new Promise(resolve => immediate(resolve));

  // @ref LLP 0019.003#6-source-loader — require has its own view of default
  // exports. Keep the original namespace intact for static and dynamic import.
  function requireExports(record) {
    const ns = record.ns;
    if (Object.hasOwn(ns, "module.exports")) return ns["module.exports"];
    if (!Object.hasOwn(ns, "default") || Object.hasOwn(ns, "__esModule")) return ns;
    if (!record.facade) {
      const facade = Object.create(null);
      Object.defineProperty(facade, Symbol.toStringTag, {value:"Module"});
      Object.defineProperty(facade, "__esModule", {value:true, enumerable:true});
      for (const key of Object.keys(ns))
        Object.defineProperty(facade, key, {get: () => ns[key], enumerable:true});
      record.facade = Object.preventExtensions(facade);
    }
    return record.facade;
  }
  function asyncRequireError(path, parent) {
    const stack = requireStack(parent);
    const err = new Error("require() cannot be used on an ESM graph with top-level await. " +
      "Use import() instead.\nRequired module: " + path +
      (stack.length ? "\nRequire stack:\n- " + stack.join("\n- ") : ""));
    err.code = "ERR_REQUIRE_ASYNC_MODULE";
    return Object.defineProperty(err, "requireStack", {value:stack, writable:true, configurable:true});
  }
  function requireESM(record, parent) {
    if (record.async) throw asyncRequireError(record.key, parent);
    record.evaluate();
    return requireExports(record);
  }

  function namespace(path, value, ns) {
    if (namespaces.has(path)) return namespaces.get(path);
    if (!ns) ns = Object.create(null);
    if (!Object.isFrozen(ns)) {
      if (!path.endsWith(".json")) {
        if (value != null && (typeof value === "object" || typeof value === "function")) {
          Object.assign(ns, value);
        }
        ns["module.exports"] = value;
      }
      ns.default = value;
      Object.freeze(ns);
    }
    namespaces.set(path, ns);
    return ns;
  }

  // @ref LLP 0019.003#45-worker-threads — capture the original flags before
  // any user code can change process.execArgv. Workers can override the list.
  function parsePreloads(flags) {
    const requires = [], imports = [];
    let sourceMaps = false;
    for (let i = 0; i < flags.length; i++) {
      const flag = flags[i];
      if (flag === "--enable-source-maps" || flag === "--no-enable-source-maps") {
        sourceMaps = flag === "--enable-source-maps";
        continue;
      }
      const eq = flag.indexOf("=");
      const name = eq < 0 ? flag : flag.slice(0, eq);
      const valid = name === "--require" || name === "--import" || (name === "-r" && eq < 0);
      const spec = eq < 0 ? flags[++i] : flag.slice(eq + 1);
      if (!valid || !spec || (eq < 0 && spec.startsWith("-"))) {
        const detail = valid ? flag + " requires an argument" : flag;
        throw Object.assign(new Error("Initiated Worker with invalid execArgv flags: " + detail),
          {code:"ERR_WORKER_INVALID_EXEC_ARGV"});
      }
      (name === "--import" ? imports : requires).push(spec);
    }
    return {requires, imports, sourceMaps};
  }
  const inherited = preloads ?? proc.execArgv;
  ctx.workerExecArgv = flags => {
    if (flags == null) return inherited.slice();
    if (!Array.isArray(flags))
      throw Object.assign(new TypeError("Worker execArgv must be an array"), {code:"ERR_INVALID_ARG_TYPE"});
    const result = flags.map(String);
    parsePreloads(result);
    return result;
  };
  proc.execArgv = inherited.slice();
  let startup = inherited.length ? parsePreloads(inherited) : undefined;
  if (startup?.sourceMaps) proc.setSourceMapsEnabled(true);
  if (startup && !startup.requires.length && !startup.imports.length) startup = undefined;

  // @ref LLP 0019.003#6-source-loader — nested loads must never replay flags.
  function start({requires, imports}, evaluate, isESM) {
    const dir = proc.cwd();
    const parent = new Module("internal/preload");
    parent.paths = searchPaths(dir);
    const require = bindRequire(parent, dir);
    importedMain = imports.length > 0;
    isPreloading = true;
    try { for (const spec of requires) require(spec); }
    finally { isPreloading = false; }
    if (!importedMain && !isESM && !ctx.hookImport) return evaluate();

    // The CommonJS entry checkpoint happens after evaluation. When the entry
    // will start asynchronously, finish preload ticks before any promise jobs.
    globalThis.__ibex_drain_ticks();
    async function runImports() {
      const base = modules["node:url"].pathToFileURL(pathResolve(dir, "index.js")).href;
      if (!imports.length) await nextTurn();
      for (const spec of imports) await link.importFile(base, spec);
      if (ctx.hookImport) return ctx.hookImport(undefined, ctx.pathToFileURL(entry).href);
      return evaluate();
    }
    // An asynchronous failure must stop startup even with live handles.
    return runImports().catch(err => proc.nextTick(() => { throw err; }));
  }

  function link(paths, initializers, mods, asyncFlags) {
    const count = paths.length;
    const original = mods[count];
    const root = request;
    // A runtime graph with an async entry calls the lazy import helper,
    // which catches exceptions. Reject synchronous loads before registration
    // so an error reaches require() itself and no partial graph survives.
    if (root) {
      for (let id = 0; id < count; id++) {
        if (asyncFlags[id] && paths[id]?.startsWith("file:") && fileURLToPath(paths[id]) === root.path)
          throw asyncRequireError(root.path, root.parent);
      }
    }
    for (let id = 0; id < count; id++) {
      const path = paths[id];
      if (!path || path.startsWith("__ibex_")) continue;
      if (path.startsWith("file:")) {
        const file = fileURLToPath(path);
        const prefix = "/__ibex_node/";
        const key = file.startsWith(prefix) ? file.slice(prefix.length, -".mjs".length) : file;
        let record = esm.get(key);
        if (record) mods[id] = record.ns;
        else {
          record = { key, async: asyncFlags[id], ns: mods[id], evaluate() {
            if (!record.started) {
              record.started = true;
              ctx.registerSourceMap(key, initializers[id], sourceMapInfo);
            }
            return original(id);
          }};
          esm.set(key, record);
        }
        paths[id] = record;
        continue;
      }
      if (cache[path] || pending[path]) continue;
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
    }

    function run(id, parent) {
      const path = paths[id];
      if (path && typeof path === "object") return parent ? requireESM(path, parent) : path.evaluate();
      if (!path || path.startsWith("__ibex_")) {
        if (parent && path && path.startsWith("__ibex_node/")) {
          const spec = path.slice("__ibex_node/".length, -".cjs".length);
          if (!spec.startsWith("node:") && cache[spec]) return cache[spec].exports;
        }
        const result = original(id);
        return parent ? mods[count + 2][id].exports : result;
      }
      if (parent) return requireFile(path, parent);
      if (path === entry || (root && path === root.path)) {
        requireFile(path, root ? root.parent : null);
        return;
      }
      if (!namespaces.has(path)) {
        const value = requireFile(path, undefined);
        namespace(path, value, mods[id]);
      }
      mods[id] = namespaces.get(path);
      if (!path.endsWith(".json")) mods[count + 2][id] = cache[path] || { exports: mods[id].default };
    }
    if (!startup) return run;
    return function bootstrap(id, parent) {
      if (!startup) return run(id, parent);
      const flags = startup;
      startup = undefined;
      return start(flags, () => run(id, parent), typeof paths[id] === "object");
    };
  }

  link.start = () => {
    const flags = startup;
    startup = undefined;
    return start(flags, () => load(entry, Object.keys(cache).concat(Object.keys(pending))),
      /\.(mjs|mts|ts|tsx)$/.test(entry));
  };
  link.importMeta = url => {
    url = ctx.originalModuleURL?.(url) ?? url;
    if (!url.startsWith("file:"))
      return Object.assign(Object.create(null), {url,main:false,resolve:spec => new URL(spec,url).href});
    const filename = fileURLToPath(url);
    const dirname = pathDirname(filename);
    function resolve(specifier) {
      const spec = String(specifier);
      if (spec.startsWith("node:")) return spec;
      if (lookup(spec) !== undefined) return "node:" + spec;
      if (/^(?:\.{0,2}\/|[a-z][a-z\d+.-]*:)/i.test(spec)) return new URL(spec, url).href;
      const path = load(dirname, spec, true);
      if (path === null) return "node:" + spec;
      if (path === undefined) {
        const err = new Error("Cannot find package '" + spec + "' imported from " + filename);
        err.code = "ERR_MODULE_NOT_FOUND";
        throw err;
      }
      return modules["node:url"].pathToFileURL(path).href;
    }
    return Object.assign(Object.create(null), { dirname, filename, main: filename === entry, resolve, url });
  };

  // A dynamic import always crosses an asynchronous boundary, even if its
  // initializer was bundled. A synchronous require still finishes in this turn.
  link.deferImport = (loader, id, base, spec, options) => nextTurn().then(() =>
    ctx.hookImport ? ctx.hookImport(base, spec, options) : loader(id));
  link.importFile = async (base, specifier, options) => {
    const spec = `${specifier}`;
    await nextTurn();
    if (ctx.hookImport) return ctx.hookImport(base, spec, options);
    const builtin = lookup(spec);
    const dir = pathDirname(fileURLToPath(base));
    const path = builtin !== undefined ? (spec.startsWith("node:") ? spec : "node:" + spec)
      : load(dir, spec.startsWith("file:") ? fileURLToPath(spec) : spec, true);
    if (!path) {
      const err = new Error("Cannot find module '" + spec + "' imported from " + base);
      err.code = path === null ? "ERR_NOT_IMPLEMENTED"
        : spec.startsWith("node:") ? "ERR_UNKNOWN_BUILTIN_MODULE" : "ERR_MODULE_NOT_FOUND";
      throw err;
    }
    if (path.endsWith(".json") && options?.with?.type !== "json") {
      const err = new TypeError("JSON module requires an import attribute of type json");
      err.code = "ERR_IMPORT_ATTRIBUTE_MISSING";
      throw err;
    }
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
    if (builtin !== undefined) return namespace(path, builtin);
    if (cache[path] || pending[path] || path.endsWith(".json")) {
      return namespace(path, requireFile(path, undefined));
    }
    if (!/\.(mjs|js|cjs|ts|mts|cts)$/.test(path)) {
      const err = new TypeError("Unsupported import extension: " + path);
      err.code = "ERR_UNKNOWN_FILE_EXTENSION";
      throw err;
    }
    return load(path, Object.keys(cache).concat(Object.keys(pending)));
  }

  // A graph prepared by asynchronous hooks uses these same live records.
  ctx.importHookGraph = async (id, rows) => {
    const builtin = id.startsWith("node:") ? lookup(id) : undefined;
    if (builtin !== undefined || namespaces.has(id) || esm.get(id)?.started || cache[id]) {
      return importResolved(id, builtin);
    }
    // Literal imports may have a precompiled initializer for the original
    // source. Replace only unstarted records, leaving live bindings intact.
    for (let i = 0; i < rows.length;) {
      if (rows[i] === "edge") { i += 4; continue; }
      const key = rows[i+1];
      if (!esm.get(key)?.started) esm.delete(key);
      delete pending[key];
      i += 3;
    }
    return load(id, [], rows);
  };

  Object.defineProperty(globalThis, "__ibex_link_source", {value: link, configurable: true, writable: true});
  return !!startup;
}
