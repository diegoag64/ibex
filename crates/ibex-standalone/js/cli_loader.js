// @ref LLP 0019.003#6-source-loader — one filename cache shared by all graphs in this VM.
export function init(load, entry) {
  const { modules, pathDirname, fileURLToPath, proc, readFileSync } = globalThis.__ibex_cli_handle._ctx;
  const cache = Object.create(null);
  let main;
  function createRequire(base) {
    const filename = base instanceof URL || String(base).startsWith("file:")
      ? fileURLToPath(base) : String(base);
    const dir = pathDirname(filename);
    function resolve(spec) {
      if (proc.getBuiltinModule(spec) !== undefined) return spec;
      if (spec.startsWith("node:")) {
        const err = new Error("No such built-in module: " + spec);
        err.code = "ERR_UNKNOWN_BUILTIN_MODULE";
        throw err;
      }
      const path = load(dir, spec);
      if (path === undefined) {
        const err = new Error("Cannot find module '" + spec + "'");
        err.code = "MODULE_NOT_FOUND";
        throw err;
      }
      return path;
    }
    function require(spec) {
      const builtin = proc.getBuiltinModule(spec);
      if (builtin !== undefined) return builtin;
      const path = resolve(spec);
      if (cache[path]) return cache[path].exports;
      if (path.endsWith(".json")) {
        const exports = JSON.parse(readFileSync(path, "utf8"));
        cache[path] = { filename: path, exports };
        return exports;
      }
      if (!/\.(cjs|js)$/.test(path)) {
        const err = new Error("Unsupported runtime module: " + path);
        err.code = "ERR_NOT_IMPLEMENTED";
        throw err;
      }
      try {
        const ns = load(path, Object.keys(cache));
        return cache[path] ? cache[path].exports : ns;
      } catch (err) {
        delete cache[path];
        throw err;
      }
    }
    require.resolve = resolve;
    require.cache = cache;
    require.main = main;
    return require;
  }

  modules["node:module"].createRequire = createRequire;
  globalThis.__ibex_register_cjs = (mod, filename) => {
    if (filename.startsWith("__ibex_node/")) return mod;
    if (cache[filename]) return cache[filename];
    cache[filename] = mod;
    if (filename === entry) main = mod;
    mod.id = mod === main ? "." : filename;
    mod.filename = filename;
    mod.path = pathDirname(filename);
    mod.require = createRequire(filename);
    return mod;
  };
}
