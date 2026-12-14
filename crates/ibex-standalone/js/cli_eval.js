// @ref LLP 0019.003#3-built-in-identity-and-discovery — only -e and -p.
export function init() {
  const lookup = process.getBuiltinModule;
  const Module = lookup("module");
  const entry = new Module("[eval]");
  entry.filename = lookup("path").resolve("[eval]");
  globalThis.module = entry;
  globalThis.exports = entry.exports;
  globalThis.__dirname = ".";
  globalThis.__filename = "[eval]";
  for (const name of Module.builtinModules) {
    if (name.includes("/") || name.startsWith("node:") || Object.hasOwn(globalThis,name)) continue;
    Object.defineProperty(globalThis, name, {
      configurable: true,
      get() { return lookup(name); },
      set(value) {
        Object.defineProperty(globalThis, name, {value, enumerable:true, writable:true, configurable:true});
      }
    });
  }
}
