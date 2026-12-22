// @ref LLP 0019.003#63-script-contexts — install language globals in
// both kinds of source realm. Script contexts have no process or timers.
export function init(host, handle = {}) {
  // Annex B codecs operate on individual UTF-16 units. ESLint loads both
  // globals while building its table of known pure functions.
  const legacyCodecs = {
    escape(value) {
      const s = `${value}`;
      let out = "";
      for (let i = 0; i < s.length; i++) {
        const c = s.charCodeAt(i);
        if (c >= 48 && c <= 57 || c >= 65 && c <= 90 || c >= 97 && c <= 122 ||
            "@*_+-./".includes(s[i])) out += s[i];
        else out += (c < 256 ? "%" : "%u") + c.toString(16).toUpperCase().padStart(c < 256 ? 2 : 4, "0");
      }
      return out;
    },
    unescape(value) {
      const s = `${value}`;
      let out = "";
      for (let i = 0; i < s.length; i++) {
        if (s[i] === "%") {
          const wide = s[i + 1] === "u", start = i + (wide ? 2 : 1), width = wide ? 4 : 2;
          const hex = s.slice(start, start + width);
          if (hex.length === width && /^[0-9a-fA-F]+$/.test(hex)) {
            out += String.fromCharCode(parseInt(hex, 16));
            i = start + width - 1;
            continue;
          }
        }
        out += s[i];
      }
      return out;
    },
  };
  for (const name of ["escape", "unescape"]) {
    // The web-apis VM already supplies these, including in locked embedded realms.
    if (Object.hasOwn(globalThis, name)) continue;
    Object.defineProperty(globalThis, name, { value: legacyCodecs[name], configurable: true, writable: true });
  }

  if (!handle._ctx || handle._ctx.standalone) {
    if (handle._ctx) handle._ctx.installGC = (collect,schedule) => installGC(collect,schedule,host.gcTiming);
    else if (host) installGC(host,fn => handle.scheduleGC(fn));
    installSuppressedError();
    installFinalizers(handle, handle._ctx?.proc.nextTick ?? queueMicrotask);
  }
  return handle;
}

// @ref LLP 0019.003#48-standalone-finalizers — the legacy one-argument
// form requests a minor collection unless an option is recognized.
function installGC(collect,schedule,timing) {
  const {Promise} = globalThis;
  function gc() {
    const value = arguments[0];
    let minor = arguments.length !== 0, async = false, last = false;
    if (value && (typeof value === "object" || typeof value === "function")) {
      const {type,execution,flavor} = value;
      if (type === "major-snapshot") throw Object.assign(
        new Error("V8 heap snapshots are unavailable"),{code:"ERR_NOT_IMPLEMENTED"});
      async = execution === "async";
      last = flavor === "last-resort";
      if (type === "major" || type === "minor" || async || execution === "sync" || last || flavor === "regular")
        minor = type === "minor";
    }
    function perform() {
      const report = timing?.();
      collect(minor);
      report?.("gc",{kind:minor ? 1 : 4,flags:last && !minor ? 16 : 4});
    }
    if (async) return new Promise((resolve,reject) => schedule(() => {
      try { perform(); resolve(); } catch (error) { reject(error); }
    }));
    perform();
  }
  void gc.prototype; // Materialize the ordinary function's own prototype before reflection.
  Object.defineProperty(globalThis,"gc",{value:gc,enumerable:true,writable:true,configurable:false});
}

// @ref LLP 0019.003#43-async-context — cleanup errors retain the original
// abrupt completion, including errors from earlier cleanup calls.
function installSuppressedError() {
  function SuppressedError(error, suppressed, message) {
    const result = Reflect.construct(Error, [message], new.target || SuppressedError);
    Object.defineProperties(result, {
      error:{value:error, writable:true, configurable:true},
      suppressed:{value:suppressed, writable:true, configurable:true},
    });
    return result;
  }
  Object.setPrototypeOf(SuppressedError, Error);
  Object.setPrototypeOf(SuppressedError.prototype, Error.prototype);
  Object.defineProperties(SuppressedError.prototype, {
    name:{value:"SuppressedError", writable:true, configurable:true},
    message:{value:"", writable:true, configurable:true},
  });
  Object.defineProperty(globalThis,"SuppressedError",
    {value:SuppressedError, writable:true, configurable:true});
}

// @ref LLP 0019.003#48-standalone-finalizers — hold the registration
// strongly only as long as its registry lives. Targets and tokens can die
// independently. No JS callback runs inside the collector.
function installFinalizers(handle, schedule) {
  const active = new Set();
  const Ref = WeakRef, Group = Set, Index = WeakMap;
  function disarm(state) {
    if (!state.cells.size) active.delete(state.owner);
    if (!active.size) handle.onFinalize = undefined;
  }
  class FinalizationRegistry {
    #state;
    static #sweep() {
      for (const owner of active) {
        const registry = owner.deref();
        if (!registry) { active.delete(owner); continue; }
        const state = registry.#state;
        for (const cell of state.cells) {
          if (cell.target.deref() !== undefined) continue;
          schedule(() => {
            // An earlier cleanup may have unregistered this same token.
            if (!state.cells.delete(cell)) return;
            // If target and token were identical the weak key died with it.
            const token = cell.token?.deref();
            if (token !== undefined) {
              const group = state.tokens.get(token);
              if (group === cell) state.tokens.delete(token);
              else group?.delete(cell);
            }
            disarm(state);
            Reflect.apply(state.cleanup,undefined,[cell.value]);
          });
        }
      }
      if (!active.size) handle.onFinalize = undefined;
    }
    constructor(cleanup) {
      if (typeof cleanup !== "function") throw new TypeError("Expected a cleanup callback");
      this.#state = {owner:new Ref(this),cleanup,cells:new Group(),tokens:new Index()};
    }
    register(target,value,token = undefined) {
      const state = this.#state;
      if (target === value) throw new TypeError("Target and holdings must differ");
      // @ref LLP 0019.003#48-standalone-finalizers — index by weak token,
      // promoting to a group only when several cells share the same token.
      const cell = {target:new Ref(target),value,token:undefined};
      if (token !== undefined) {
        if (token !== target) cell.token = new Ref(token);
        const group = state.tokens.get(token);
        if (!group) state.tokens.set(token,cell);
        else if (group instanceof Group) group.add(cell);
        else state.tokens.set(token,new Group([group,cell]));
      }
      state.cells.add(cell);
      if (state.cells.size === 1) {
        active.add(state.owner);
        handle.onFinalize = FinalizationRegistry.#sweep;
      }
    }
    unregister(token) {
      const state = this.#state;
      const group = state.tokens.get(token);
      if (!group) {
        new Ref(token); // Validate even when there is no registration.
        return false;
      }
      state.tokens.delete(token);
      if (group instanceof Group) {
        if (!group.size) return false;
        for (const cell of group) state.cells.delete(cell);
      } else state.cells.delete(group);
      disarm(state);
      return true;
    }
  }
  Object.defineProperty(FinalizationRegistry.prototype, Symbol.toStringTag,
    {value:"FinalizationRegistry",configurable:true});
  Object.defineProperty(globalThis,"FinalizationRegistry",
    {value:FinalizationRegistry,writable:true,enumerable:false,configurable:true});
}
