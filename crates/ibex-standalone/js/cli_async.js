// @ref LLP 0019.003#43-async-context — a captured frame has a fixed view of
// the stores. Writes fork the map so sibling continuations cannot share changes.
export function init(host, handle) {
  const ctx = handle._ctx;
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
      return { [Symbol.dispose]() {
        if (disposed) return;
        disposed = true;
        restore(key,saved,entered);
      } };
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
      super();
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
}
