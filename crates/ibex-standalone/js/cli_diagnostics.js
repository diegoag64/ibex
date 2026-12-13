// @ref LLP 0019.003#42-diagnostics-channels — keep subscriptions in the VM
// that owns the publisher. An inactive channel can disappear after collection.
export function init(host, handle) {
  const {modules,proc} = handle._ctx;
  const channels = new Map();
  let sweep;
  function invalid(name, expected, field = "argument") {
    const err = new TypeError('The "' + name + '" ' + field + ' must be ' + expected);
    err.code = "ERR_INVALID_ARG_TYPE";
    Object.defineProperty(err, "toString", {
      configurable:true, value() { return this.name + " [" + this.code + "]: " + this.message; },
    });
    throw err;
  }
  function callback(fn, name) {
    if (typeof fn !== "function") invalid(name, "of type function");
  }
  function report(error) {
    proc.nextTick(() => {
      if (!proc.emit("uncaughtException", error, "uncaughtException")) throw error;
    });
  }
  function lookup(name) {
    const slot = channels.get(name);
    return slot?.active || slot?.ref.deref();
  }
  function retain(c) {
    const slot = channels.get(c.name);
    if (slot?.ref.deref() === c) slot.active = c.hasSubscribers ? c : null;
  }
  function register(c) {
    // Sweep a bounded number of dead weak references per registration.
    // WeakRef alone would retain the keys of short-lived named channels.
    sweep ||= channels.entries();
    for (let i = 0; i < 4; i++) {
      const item = sweep.next();
      if (item.done) { sweep = undefined; break; }
      const [key,slot] = item.value;
      if (!slot.active && !slot.ref.deref()) channels.delete(key);
    }
    channels.set(c.name, {ref:new WeakRef(c),active:null});
  }

  class Channel {
    constructor(name) {
      if (typeof name !== "string" && typeof name !== "symbol")
        invalid("channel", "one of type string or symbol");
      this.name = name;
      this._index = undefined;
      this._subscribers = [];
      this._stores = new Map();
      register(this);
    }
    get hasSubscribers() { return this._subscribers.length > 0 || this._stores.size > 0; }
    subscribe(fn) {
      callback(fn, "subscription");
      this._subscribers.push(fn);
      retain(this);
    }
    unsubscribe(fn) {
      const i = this._subscribers.indexOf(fn);
      if (i < 0) return false;
      this._subscribers.splice(i,1);
      retain(this);
      return true;
    }
    publish(data) {
      for (const subscriber of this._subscribers.slice()) {
        try { subscriber(data,this.name); } catch (error) { report(error); }
      }
    }
    bindStore(store, transform) {
      if (transform !== undefined) callback(transform, "transform");
      this._stores.set(store,transform);
      retain(this);
    }
    unbindStore(store) {
      const found = this._stores.delete(store);
      retain(this);
      return found;
    }
    runStores(data, fn, receiver, ...args) {
      if (!this._stores.size) {
        if (this.hasSubscribers) this.publish(data);
        return Reflect.apply(fn,receiver,args);
      }
      const entries = Array.from(this._stores.entries());
      const enter = () => {
        if (!entries.length) {
          this.publish(data);
          return Reflect.apply(fn,receiver,args);
        }
        const [store,transform] = entries.pop();
        let value = data;
        try { if (transform) value = transform(data); }
        catch (error) { report(error); return enter(); }
        return store.run(value,enter);
      };
      return enter();
    }
    withStoreScope(data) {
      const scopes = [];
      for (const [store,transform] of this._stores) {
        try { scopes.push(store.withScope(transform ? transform(data) : data)); }
        catch (error) { report(error); }
      }
      this.publish(data);
      return { [Symbol.dispose]() {
        while (scopes.length) scopes.pop()[Symbol.dispose]();
      } };
    }
  }
  function channel(name) { return lookup(name) || new Channel(name); }
  const hasSubscribers = name => lookup(name)?.hasSubscribers ?? false;
  const subscribe = (name, fn) => channel(name).subscribe(fn);
  const unsubscribe = (name, fn) => channel(name).unsubscribe(fn);

  const pair = ["start","end"];
  const phases = ["start","end","asyncStart","asyncEnd","error"];
  function resolveGroup(target, source, keys) {
    if (typeof source !== "string" && (!source || typeof source !== "object"))
      invalid("nameOrChannels", "of type string or an instance of TracingChannel or Object");
    for (const key of keys) {
      const c = typeof source === "string" ? channel("tracing:" + source + ":" + key) : source[key];
      if (c == null) throw new TypeError("Cannot convert undefined or null to object");
      if (!(c instanceof Channel)) invalid("nameOrChannels." + key, "an instance of Channel", "property");
      target[key] = c;
    }
  }
  function update(target, handlers, remove) {
    let ok = true;
    for (const key of target._keys) {
      const fn = handlers[key];
      if (fn === undefined) continue;
      if (!remove) target[key].subscribe(fn);
      else if (!target[key].unsubscribe(fn)) ok = false;
    }
    return ok;
  }
  class BoundedChannel {
    constructor(source) { resolveGroup(this,source,pair); }
    get _keys() { return pair; }
    get hasSubscribers() { return this._keys.some(k => this[k].hasSubscribers); }
    subscribe(handlers) { update(this,handlers,false); }
    unsubscribe(handlers) { return update(this,handlers,true); }
    run(data,fn,receiver,...args) {
      if (!this.hasSubscribers) return Reflect.apply(fn,receiver,args);
      return this.start.runStores(data, () => {
        try { return Reflect.apply(fn,receiver,args); }
        finally { this.end.publish(data); }
      });
    }
    withScope(data) {
      const scope = this.start.withStoreScope(data);
      let closed = false;
      return { [Symbol.dispose]: () => {
        if (closed) return;
        closed = true;
        try { this.end.publish(data); }
        finally { scope[Symbol.dispose](); }
      } };
    }
  }

  class TracingChannel {
    constructor(source) { resolveGroup(this,source,phases); }
    get _keys() { return phases; }
    get hasSubscribers() { return this._keys.some(k => this[k].hasSubscribers); }
    subscribe(handlers) { update(this,handlers,false); }
    unsubscribe(handlers) { return update(this,handlers,true); }
    _trace(data, run) {
      return this.start.runStores(data, () => {
        try { return run(); }
        catch (error) {
          data.error = error;
          this.error.publish(data);
          throw error;
        } finally { this.end.publish(data); }
      });
    }
    _settle(data, failed, value, fn) {
      if (failed) {
        data.error = value;
        this.error.publish(data);
      } else data.result = value;
      return this.asyncStart.runStores(data, () => {
        try { return fn(); }
        finally { this.asyncEnd.publish(data); }
      });
    }
    traceSync(fn, data = {}, receiver, ...args) {
      if (!this.hasSubscribers) return Reflect.apply(fn,receiver,args);
      return this._trace(data, () => data.result = Reflect.apply(fn,receiver,args));
    }
    tracePromise(fn, data = {}, receiver, ...args) {
      if (!this.hasSubscribers) return Reflect.apply(fn,receiver,args);
      return this._trace(data, () => {
        const result = Reflect.apply(fn,receiver,args);
        if (typeof result?.then !== "function") {
          proc.emitWarning("tracePromise was called with the function '" + (fn.name || "<anonymous>") +
            "', which returned a non-thenable.");
          return data.result = result;
        }
        const standard = Object.getPrototypeOf(result) === Promise.prototype;
        const continuation = result.then(
          value => this._settle(data,false,value,() => value),
          error => this._settle(data,true,error,() => { if (standard) throw error; })
        );
        // A custom thenable may have methods that its continuation lacks.
        return standard ? continuation : result;
      });
    }
    traceCallback(fn, index = -1, data = {}, receiver, ...args) {
      if (!this.hasSubscribers) return Reflect.apply(fn,receiver,args);
      const i = index < 0 ? args.length + index : index;
      const original = args[i];
      callback(original, "callback");
      const group = this;
      args[i] = function (...values) {
        const failed = !!values[0];
        return group._settle(data,failed,failed ? values[0] : values[1],
          () => Reflect.apply(original,this,values));
      };
      return this._trace(data, () => Reflect.apply(fn,receiver,args));
    }
  }
  modules["node:diagnostics_channel"] = {
    Channel, channel, subscribe, unsubscribe, hasSubscribers, BoundedChannel,
    boundedChannel: name => new BoundedChannel(name),
    tracingChannel: name => new TracingChannel(name),
  };
}
