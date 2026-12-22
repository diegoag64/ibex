// @ref LLP 0019.003#3-built-in-identity-and-discovery — only -e/-p install
// named built-in globals, and only after the last preload has completed.
export function init(source, execArgv, inline, print, moduleTypescript) {
  const forcedModule = moduleTypescript === undefined ? false : moduleTypescript ? "module-typescript" : "module";
  globalThis.__ibex_cli_handle._ctx.command = {
    source, execArgv, id:inline ? "[eval]" : "[stdin]", print, forcedModule,
    prepare() { if (inline) installGlobals(); }
  };
}

function installGlobals() {
  const lookup = process.getBuiltinModule;
  const Module = lookup("module");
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
