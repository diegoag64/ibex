// @ref LLP 0019.003#43-async-context — a captured frame has a fixed view of
// the stores. Writes fork the map so sibling continuations cannot share changes.
export function init(host, handle) {
  const ctx = handle._ctx;
  installSuppressedError();
  installFinalizers(handle);
  installRejections(handle);
  const hooks = new Set();
  let nextId = 1;
  const root = {id:1, trigger:0, resource:{}, stores:new Map()};
  let current = root;
  let enabled = false;

  function activate(frame) {
    // A Promise reaction holds this closure from registration until delivery.
    // Recreate the VM's private reference on snapshot restore as well.
    frame.dispatch ||= (fn, ...args) => invoke(frame, fn, undefined, args);
    host.asyncContext(frame.dispatch);
    current = frame;
  }
  function enable() {
    if (!enabled) {
      activate(current);
      enabled = true;
    }
  }
  function invoke(frame, fn, receiver, args) {
    const saved = current;
    if (saved !== frame) activate(frame);
    try { return Reflect.apply(fn, receiver, args); }
    finally { if (current !== saved) activate(saved); }
  }
  function validate(fn, name = "fn") {
    if (typeof fn !== "function")
      throw Object.assign(new TypeError('The "' + name + '" argument must be of type function'), {code:"ERR_INVALID_ARG_TYPE"});
  }
  function update(store, value) {
    const stores = new Map(current.stores);
    stores.set(store._key,value);
    const {id,trigger,resource} = current;
    return {id,trigger,resource,stores};
  }
  function restore(key, previous, entered) {
    if (current === entered) return activate(previous);
    // An enterWith on a different storage instance survives this one's run.
    const {id,trigger,resource} = current;
    const stores = new Map(current.stores);
    if (previous.stores.has(key)) stores.set(key,previous.stores.get(key));
    else stores.delete(key);
    activate({id,trigger,resource,stores});
  }

  class AsyncLocalStorage {
    constructor(options = {}) {
      this._key = Symbol();
      this._name = options?.name ?? "";
      this._default = options?.defaultValue;
      enable();
    }
    get name() { return this._name; }
    getStore() {
      return current.stores.has(this._key) ? current.stores.get(this._key) : this._default;
    }
    run(value, fn, ...args) {
      validate(fn);
      const saved = current, key = this._key;
      const entered = update(this, value);
      activate(entered);
      try {
        // Keep nested runs on the JS frame stack rather than reentering
        // the interpreter through a native Reflect.apply for each scope.
        if (!args.length) return fn();
        if (args.length === 1) return fn(args[0]);
        return fn(...args);
      } finally { restore(key,saved,entered); }
    }
    exit(fn, ...args) { return this.run(undefined,fn,...args); }
    enterWith(value) { activate(update(this,value)); }
    withScope(value) {
      const saved = current, key = this._key;
      const entered = update(this,value);
      let disposed = false;
      activate(entered);
      function dispose() {
        if (disposed) return;
        disposed = true;
        restore(key,saved,entered);
      }
      return { dispose, [Symbol.dispose]:dispose };
    }
    disable() {
      const stores = new Map(current.stores);
      stores.delete(this._key);
      this._key = Symbol();
      const {id,trigger,resource} = current;
      activate({id,trigger,resource,stores});
    }
    static bind(fn) { return AsyncResource.bind(fn); }
    static snapshot() {
      return AsyncResource.bind((fn, ...args) => Reflect.apply(fn, undefined, args));
    }
  }

  function notify(name,...args) {
    for (const hook of Array.from(hooks)) {
      const fn = hook[name];
      if (fn) fn(...args);
    }
  }
  function createHook(options) {
    const callbacks = {};
    for (const name of ["init","before","after","destroy","promiseResolve"]) {
      if (options[name] === undefined) continue;
      validate(options[name],name);
      callbacks[name] = options[name];
    }
    return {
      enable() { enable(); hooks.add(callbacks); return this; },
      disable() { hooks.delete(callbacks); return this; },
    };
  }
  class AsyncResource {
    constructor(type, options) {
      if (typeof type !== "string")
        throw Object.assign(new TypeError('The "type" argument must be of type string'), {code:"ERR_INVALID_ARG_TYPE"});
      const trigger = typeof options === "number" ? options : options?.triggerAsyncId ?? current.id;
      if (!Number.isSafeInteger(trigger) || trigger < -1)
        throw Object.assign(new RangeError("Invalid triggerAsyncId"), {code:"ERR_INVALID_ASYNC_ID"});
      enable();
      const id = ++nextId;
      this._frame = {id, trigger, resource:this, stores:current.stores};
      if (hooks.size) notify("init", id, type, trigger, this);
    }
    asyncId() { return this._frame.id; }
    triggerAsyncId() { return this._frame.trigger; }
    runInAsyncScope(fn, receiver, ...args) {
      validate(fn);
      const frame = this._frame;
      if (!hooks.size) return invoke(frame, fn, receiver, args);
      return invoke(frame, () => {
        notify("before",frame.id);
        try { return Reflect.apply(fn,receiver,args); }
        finally { notify("after",frame.id); }
      }, undefined, []);
    }
    emitDestroy() {
      if (!this._destroyed) {
        this._destroyed = true;
        if (hooks.size) notify("destroy",this.asyncId());
      }
      return this;
    }
    bind(fn, receiver) {
      validate(fn);
      const resource = this;
      const fixed = arguments.length > 1;
      function bound(...args) {
        return resource.runInAsyncScope(fn, fixed ? receiver : this, ...args);
      }
      Object.defineProperty(bound,"length",{value:fn.length,configurable:true});
      return bound;
    }
    static bind(fn, type, receiver) {
      validate(fn);
      const resource = new AsyncResource(type || fn.name || "bound-anonymous-fn");
      return arguments.length > 2 ? resource.bind(fn,receiver) : resource.bind(fn);
    }
  }

  ctx.captureCallback = (fn, type, repeat = false) => {
    if (!enabled) return fn;
    const resource = new AsyncResource(type);
    function dispatch(...args) {
      try { return resource.runInAsyncScope(fn, this, ...args); }
      finally { if (!repeat) resource.emitDestroy(); }
    }
    dispatch.destroy = () => resource.emitDestroy();
    return dispatch;
  };
  ctx.restoreContext = () => { if (enabled) activate(current); };
  // @ref LLP 0019.003#43-async-context — pool events run in the context of the pool's creation.
  class EventEmitterAsyncResource extends ctx.EventEmitter {
    constructor(options = {}) {
      super(options);
      if (typeof options === "string") options = {name:options};
      const name = options.name ?? (new.target === EventEmitterAsyncResource ? undefined : new.target.name);
      if (typeof name !== "string")
        throw Object.assign(new TypeError('The "options.name" property must be of type string'), {code:"ERR_INVALID_ARG_TYPE"});
      this._resource = new AsyncResource(name, options);
      this._resource.eventEmitter = this;
    }
    get asyncResource() { return this._resource; }
    get asyncId() { return this._resource.asyncId(); }
    get triggerAsyncId() { return this._resource.triggerAsyncId(); }
    emitDestroy() { this._resource.emitDestroy(); }
    emit(name, ...args) {
      return this._resource.runInAsyncScope(ctx.EventEmitter.prototype.emit,this,name,...args);
    }
  }
  ctx.EventEmitter.EventEmitterAsyncResource = EventEmitterAsyncResource;
  ctx.bindContext = fn => {
    const frame = current;
    return function (...args) { return invoke(frame, fn, this, args); };
  };
  ctx.modules["node:async_hooks"] = {
    AsyncLocalStorage, AsyncResource, createHook,
    executionAsyncId: () => current.id,
    triggerAsyncId: () => current.trigger,
    executionAsyncResource: () => current.resource,
  };

  // @ref LLP 0019.003#4-scheduling — async iteration owns its listeners and
  // releases them on return, abort, stream closure or error.
  const events = ctx.EventEmitter;
  const limits = new WeakMap();
  const invalid = name => Object.assign(new TypeError("Invalid " + name), {code:"ERR_INVALID_ARG_TYPE"});
  const abortError = signal => Object.assign(new Error("The operation was aborted"),
    {name:"AbortError", code:"ABORT_ERR", cause:signal.reason});
  function checkOptions(options) {
    if (!options || typeof options !== "object" || Array.isArray(options)) throw invalid("options");
    const {signal} = options;
    if (signal !== undefined && !(signal instanceof AbortSignal)) throw invalid("options.signal");
    if (signal?.aborted) throw abortError(signal);
    return signal;
  }
  events.getMaxListeners = emitter => {
    if (typeof emitter?.getMaxListeners === "function") return emitter.getMaxListeners();
    if (emitter instanceof EventTarget)
      return limits.get(emitter) ?? (emitter instanceof AbortSignal ? 0 : events.defaultMaxListeners);
    throw invalid("emitter");
  };
  events.setMaxListeners = (n = events.defaultMaxListeners, ...targets) => {
    if (typeof n !== "number") throw invalid("n");
    if (!(n >= 0))
      throw Object.assign(new RangeError("Invalid listener count"), {code:"ERR_OUT_OF_RANGE"});
    if (!targets.length) events.defaultMaxListeners = n;
    for (const target of targets) {
      if (typeof target?.setMaxListeners === "function") target.setMaxListeners(n);
      else if (target instanceof EventTarget) limits.set(target,n);
      else throw invalid("event target");
    }
  };
  events.on = (emitter, name, options = {}) => {
    const signal = checkOptions(options);
    const high = options.highWaterMark ?? options.highWatermark ?? Number.MAX_SAFE_INTEGER;
    const low = options.lowWaterMark ?? options.lowWatermark ?? 1;
    const web = typeof emitter?.on !== "function";
    if (web && typeof emitter?.addEventListener !== "function") throw invalid("emitter");
    if (!Number.isSafeInteger(high) || !Number.isSafeInteger(low) || low < 1 || high < 1)
      throw Object.assign(new RangeError("Invalid event queue water mark"), {code:"ERR_OUT_OF_RANGE"});
    if (options.close !== undefined && !Array.isArray(options.close)) throw invalid("options.close");
    const queue = [], waiters = [], subscriptions = [];
    let done = false, paused = false, error, abort;
    function listen(type, fn) {
      if (web) emitter.addEventListener(type, fn);
      else emitter.on(type, fn);
      subscriptions.push([type,fn]);
    }
    function put(...args) {
      if (done) return;
      if (waiters.length) return waiters.shift().resolve({value:args, done:false});
      queue.push(args);
      if (!paused && queue.length > high) { paused = true; emitter.pause(); }
    }
    function close() {
      if (done) return;
      done = true;
      for (const [type,fn] of subscriptions) {
        if (web) emitter.removeEventListener(type,fn);
        else emitter.removeListener(type,fn);
      }
      abort?.[Symbol.dispose]();
      if (paused) { paused = false; emitter.resume(); }
      for (const waiter of waiters) waiter.resolve({done:true,value:undefined});
      waiters.length = 0;
    }
    function fail(err) {
      if (waiters.length) waiters.shift().reject(err);
      else error = err;
      close();
    }
    listen(name, put);
    if (!web && name !== "error") listen("error",fail);
    for (const event of options.close || []) listen(event,close);
    if (signal) abort = events.addAbortListener(signal, () => fail(abortError(signal)));
    return {
      [Symbol.asyncIterator]() { return this; },
      next() {
        if (queue.length) {
          const value = queue.shift();
          if (paused && queue.length < low) { paused = false; emitter.resume(); }
          return Promise.resolve({value,done:false});
        }
        if (error !== undefined) {
          const reason = error;
          error = undefined;
          return Promise.reject(reason);
        }
        if (done) return Promise.resolve({done:true,value:undefined});
        return new Promise((resolve,reject) => waiters.push({resolve,reject}));
      },
      return() { close(); return Promise.resolve({done:true,value:undefined}); },
      throw(err) {
        if (!(err instanceof Error)) throw invalid("EventEmitter.AsyncIterator");
        fail(err);
      },
    };
  };

  const timers = ctx.modules["node:timers"];
  // The native promises and scheduler retain their clock. A mock can target
  // each public timer separately without changing a previously imported method.
  function timerPromises(timers) {
    function promiseTimer(delay, value, options, immediate) {
      return new Promise((resolve, reject) => {
        const signal = checkOptions(options);
        if (options.ref !== undefined && typeof options.ref !== "boolean") throw invalid("options.ref");
        let abort;
        function complete() { abort?.[Symbol.dispose](); resolve(value); }
        const timer = immediate ? timers.setImmediate(complete) : timers.setTimeout(complete, delay);
        if (options.ref === false) timer.unref();
        if (signal) abort = events.addAbortListener(signal, () => {
          if (immediate) timers.clearImmediate(timer);
          else timers.clearTimeout(timer);
          reject(abortError(signal));
        });
      });
    }
    return {
      setTimeout(delay = 1, value, options = {}) { return promiseTimer(delay, value, options, false); },
      setImmediate(value, options = {}) { return promiseTimer(0, value, options, true); },
      async *setInterval(delay = 1, value, options = {}) {
        const signal = checkOptions(options);
        if (options.ref !== undefined && typeof options.ref !== "boolean") throw invalid("options.ref");
        let count = 0, wake;
        const interval = timers.setInterval(() => { count++; wake?.(); }, delay);
        if (options.ref === false) interval.unref();
        const abort = signal && events.addAbortListener(signal, () => {
          timers.clearInterval(interval);
          wake?.();
        });
        try {
          while (!signal?.aborted) {
            if (!count) await new Promise(resolve => { wake = resolve; });
            wake = undefined;
            while (count) { count--; yield value; }
          }
          throw abortError(signal);
        } finally {
          timers.clearInterval(interval);
          abort?.[Symbol.dispose]();
        }
      },
    };
  }
  ctx.timerPromises = timerPromises;
  const native = timerPromises({...timers});
  class Scheduler {
    constructor() { throw Object.assign(new TypeError("Illegal constructor"), {code:"ERR_ILLEGAL_CONSTRUCTOR"}); }
    yield() {
      checkScheduler(this);
      return native.setImmediate();
    }
    wait(delay, options = {}) {
      checkScheduler(this);
      return native.setTimeout(delay, undefined, options);
    }
  }
  const scheduler = Object.create(Scheduler.prototype);
  function checkScheduler(receiver) {
    if (receiver !== scheduler)
      throw Object.assign(new TypeError("Value of this must be a Scheduler"), {code:"ERR_INVALID_THIS"});
  }
  Object.assign(timers.promises, native, {scheduler});
  const custom = Symbol.for("nodejs.util.promisify.custom");
  timers.setTimeout[custom] = timers.promises.setTimeout;
  timers.setImmediate[custom] = timers.promises.setImmediate;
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

// @ref LLP 0019.003#4-scheduling — only promises still unobserved at
// the end of a turn reach this hook. Do not retain a reported promise.
function installRejections(handle) {
  const ctx = handle._ctx, {proc,uncaught,turn} = ctx;
  const ids = new WeakMap();
  let nextId = 0, mode = "throw";
  const origin = "unhandledRejection";
  const explanation = "This error originated either by throwing inside of an async function " +
    "without a catch block, or by rejecting a promise which was not handled with .catch().";
  function describe(reason) {
    try { return String(reason); }
    catch { return "<unprintable>"; }
  }
  function fail(reason) {
    let error = reason;
    if (!(reason instanceof Error)) {
      error = new Error(explanation + ' The promise rejected with the reason "' + describe(reason) + '".');
      error.name = "UnhandledPromiseRejection";
      error.code = "ERR_UNHANDLED_REJECTION";
    }
    uncaught(error,origin);
  }
  function warn(reason,id) {
    const kind = "UnhandledPromiseRejectionWarning";
    let detail;
    try { detail = reason?.stack; } catch {}
    proc.emitWarning(typeof detail === "string" ? detail : describe(reason),kind);
    proc.emitWarning("Unhandled promise rejection. " + explanation +
      " To terminate the node process on unhandled promise rejection, use the CLI flag " +
      "`--unhandled-rejections=strict` (see https://nodejs.org/api/cli.html#cli_unhandled_rejections_mode)." +
      " (rejection id: " + id + ")",kind);
  }
  const emit = turn((...args) => proc.emit(...args));
  function report(promise,reason) {
    const id = ++nextId;
    ids.set(promise,id);
    if (mode === "strict") fail(reason);
    const observed = emit(origin,reason,promise);
    if (observed === undefined) return; // The listener itself threw.
    if (mode === "warn") warn(reason,id);
    else if (!observed && mode === "throw") fail(reason);
    else if (!observed && (mode === "strict" || mode === "warn-with-error-code")) {
      warn(reason,id);
      if (mode === "warn-with-error-code") proc.exitCode = 1;
    }
  }
  handle.onRejection = (promise,handled,reason,context) => {
    if (!handled) return context ? context(report,promise,reason) : report(promise,reason);
    const id = ids.get(promise);
    ids.delete(promise);
    if (emit("rejectionHandled",promise) === false) {
      const warning = new Error("Promise rejection was handled asynchronously (rejection id: " + id + ")");
      proc.emitWarning(Object.assign(warning,{name:"PromiseRejectionHandledWarning",id}));
    }
  };
  // @ref LLP 0019.003#6-source-loader — the stable and experimental
  // spellings set the same switch. The final occurrence wins.
  ctx.requireModuleFlag = flag => {
    if (flag === "--require-module" || flag === "--experimental-require-module") return true;
    if (flag === "--no-require-module" || flag === "--no-experimental-require-module") return false;
  };
  handle.runtimeFlags = flags => {
    proc.execArgv = flags.slice();
    ctx.silenceWarnings = flags.includes("--no-warnings");
    for (let i = 0; i < flags.length; i++) {
      const flag = flags[i];
      if (flag === "--unhandled-rejections") mode = flags[++i];
      else if (flag.startsWith("--unhandled-rejections=")) mode = flag.slice(flag.indexOf("=")+1);
    }
  };
}

// @ref LLP 0019.003#48-standalone-finalizers — hold the registration
// strongly only as long as its registry lives. Targets and tokens can die
// independently. No JS callback runs inside the collector.
function installFinalizers(handle) {
  const active = new Set();
  const states = new WeakMap();
  const Ref = WeakRef;
  function stateOf(value) {
    const state = states.get(value);
    if (!state) throw new TypeError("Incompatible FinalizationRegistry receiver");
    return state;
  }
  function disarm(state) {
    if (!state.cells.size) active.delete(state.owner);
    if (!active.size) handle.onFinalize = undefined;
  }
  function sweep() {
    for (const owner of active) {
      const registry = owner.deref();
      if (!registry) { active.delete(owner); continue; }
      const state = stateOf(registry);
      for (const cell of state.cells) {
        if (cell.target.deref() !== undefined) continue;
        handle._ctx.proc.nextTick(() => {
          // An earlier cleanup may have unregistered this same token.
          if (!state.cells.delete(cell)) return;
          disarm(state);
          Reflect.apply(state.cleanup,undefined,[cell.value]);
        });
      }
    }
    if (!active.size) handle.onFinalize = undefined;
  }
  class FinalizationRegistry {
    constructor(cleanup) {
      if (typeof cleanup !== "function") throw new TypeError("Expected a cleanup callback");
      states.set(this,{owner:new Ref(this),cleanup,cells:new Set()});
    }
    register(target,value,token = undefined) {
      const state = stateOf(this);
      if (target === value) throw new TypeError("Target and holdings must differ");
      state.cells.add({target:new Ref(target),value,token:token === undefined ? undefined : new Ref(token)});
      active.add(state.owner);
      handle.onFinalize = sweep;
    }
    unregister(token) {
      const state = stateOf(this);
      new Ref(token); // Same validity rules as a registration token.
      let removed = false;
      for (const cell of state.cells) {
        if (cell.token?.deref() === token) {
          state.cells.delete(cell);
          removed = true;
        }
      }
      disarm(state);
      return removed;
    }
  }
  Object.defineProperty(FinalizationRegistry.prototype, Symbol.toStringTag,
    {value:"FinalizationRegistry",configurable:true});
  Object.defineProperty(globalThis,"FinalizationRegistry",
    {value:FinalizationRegistry,writable:true,configurable:true});
}
