// @ref LLP 0019.003#3-built-in-identity-and-discovery — share one constructor
// across process, streams, legacy subclasses and both module loaders.
export function init() {
  return function createEvents(context) {
    const apply = Reflect.apply;
    const capture = Symbol("kCapture");
    const rejection = Symbol.for("nodejs.rejection");
    const monitor = Symbol("events.errorMonitor");
    let limit = 10;

    function initEmitter(target) {
      target._events = Object.create(null);
      target._eventsCount = 0;
    }
    function captureFlag(name, value) {
      if (typeof value !== "boolean") throw context().argumentTypeError(name,"boolean",value);
      return value;
    }
    function EventEmitter(options) { EventEmitter.init.call(this,options); }
    EventEmitter.usingDomains = false;
    EventEmitter.init = function init(options) {
      if (!Object.hasOwn(this,"_events") || !this._events) initEmitter(this);
      // @ref LLP 0019.003#3-built-in-identity-and-discovery — only explicit
      // initialization resets zero. The first .on() may follow setMaxListeners(0).
      this._maxListeners = this._maxListeners || undefined;
      const enabled = options?.captureRejections;
      this[capture] = (enabled != null && captureFlag("options.captureRejections",enabled))
        || EventEmitter.prototype[capture];
    };
    function maxListeners(name,n) {
      if (typeof n !== "number") throw context().argumentTypeError(name,"number",n);
      if (!(n >= 0)) throw Object.assign(new RangeError('The value of "' + name +
        '" is out of range. It must be >= 0. Received ' + n), {code:"ERR_OUT_OF_RANGE"});
      return n;
    }
    function check(fn) {
      if (typeof fn !== "function") throw context().argumentTypeError("listener","function",fn);
    }
    function add(target,type,fn,first) {
      check(fn);
      if (!target._events) initEmitter(target);
      // The hook can install another listener or replace the whole map.
      if (target._events.newListener) target.emit("newListener",type,fn.listener || fn);
      const events = target._events;
      let list = events[type];
      if (!list) {
        events[type] = fn;
        target._eventsCount++;
        return target;
      }
      if (typeof list === "function") {
        list = events[type] = first ? [fn,list] : [list,fn];
      } else if (first) list.unshift(fn);
      else list.push(fn);
      const max = target._maxListeners ?? limit;
      if (max && list.length > max && !list.warned) {
        list.warned = true;
        const description = target.constructor?.name || "EventEmitter";
        const warning = new Error("Possible EventEmitter memory leak detected. " + list.length +
          " " + String(type) + " listeners added to [" + description + "]. MaxListeners is " +
          max + ". Use emitter.setMaxListeners() to increase limit");
        context().proc.emitWarning(Object.assign(warning, {
          name:"MaxListenersExceededWarning",emitter:target,type,count:list.length,
        }));
      }
      return target;
    }
    function wrap(target,type,fn) {
      check(fn);
      let fired = false;
      function onceWrapper(...args) {
        if (fired) return;
        fired = true;
        target.removeListener(type,onceWrapper);
        return apply(fn,target,args);
      }
      onceWrapper.listener = fn;
      return onceWrapper;
    }
    function snapshot(target,type) {
      const list = target._events?.[type];
      return typeof list === "function" ? [list] : list ? list.slice() : [];
    }
    function unhandled(value) {
      if (value instanceof Error) throw value;
      let message;
      try { message = context().modules["node:util"].inspect(value); }
      catch { message = String(value); }
      throw Object.assign(new Error("Unhandled error. (" + message + ")"),
        {code:"ERR_UNHANDLED_ERROR",context:value});
    }
    function reject(target,err,type,args) {
      if (typeof target[rejection] === "function") return target[rejection](err,type,...args);
      // An async error handler rejecting in turn must not recurse.
      const enabled = target[capture];
      try {
        target[capture] = false;
        target.emit("error",err);
      } finally { target[capture] = enabled; }
    }
    function invoke(target,fn,type,args) {
      const result = apply(fn,target,args);
      if (result != null && target[capture]) observe(target,result,type,args);
    }
    function observe(target,result,type,args) {
      try {
        const then = result.then;
        if (typeof then === "function")
          then.call(result,undefined,err => context().proc.nextTick(reject,target,err,type,args));
      } catch (err) { target.emit("error",err); }
    }
    const proto = EventEmitter.prototype;
    // Enumerable methods also support packages mixing the prototype into
    // another object without invoking the constructor.
    Object.assign(proto,{
      _events:undefined, _eventsCount:0, _maxListeners:undefined, [capture]:false,
      setMaxListeners(n) { this._maxListeners = maxListeners("n",n); return this; },
      getMaxListeners() { return this._maxListeners ?? limit; },
      addListener(type,fn) { return add(this,type,fn,false); },
      prependListener(type,fn) { return add(this,type,fn,true); },
      once(type,fn) { return this.on(type,wrap(this,type,fn)); },
      prependOnceListener(type,fn) { return this.prependListener(type,wrap(this,type,fn)); },
      removeListener(type,fn) {
        check(fn);
        const events = this._events;
        const list = events?.[type];
        if (!list) return this;
        let removed = fn;
        if (typeof list === "function") {
          if (list !== fn && list.listener !== fn) return this;
          removed = list.listener || list;
          delete events[type];
          this._eventsCount--;
        } else {
          let i = list.length - 1;
          while (i >= 0 && list[i] !== fn && list[i].listener !== fn) i--;
          if (i < 0) return this;
          list.splice(i,1);
          if (list.length === 1) events[type] = list[0];
        }
        if (events.removeListener) this.emit("removeListener",type,removed);
        return this;
      },
      removeAllListeners(type) {
        if (!this._events) return this;
        if (type === undefined) {
          if (this._events.removeListener) {
            for (const key of Reflect.ownKeys(this._events))
              if (key !== "removeListener") this.removeAllListeners(key);
            this.removeAllListeners("removeListener");
          }
          this._events = Object.create(null);
          this._eventsCount = 0;
        } else if (this._events.removeListener) {
          const list = snapshot(this,type);
          for (let i = list.length - 1; i >= 0; i--) this.removeListener(type,list[i]);
        } else if (this._events[type]) {
          delete this._events[type];
          this._eventsCount--;
        }
        return this;
      },
      listeners(type) { return snapshot(this,type).map(fn => fn.listener || fn); },
      rawListeners(type) { return snapshot(this,type); },
      listenerCount(type,listener) {
        const list = this._events?.[type];
        if (!list) return 0;
        const any = typeof listener !== "function";
        if (typeof list === "function") return any || list === listener || list.listener === listener ? 1 : 0;
        if (any) return list.length;
        return list.filter(fn => fn === listener || fn.listener === listener).length;
      },
      eventNames() { return this._events ? Reflect.ownKeys(this._events) : []; },
      emit(type,...args) {
        if (type === "error" && this._events?.[monitor]) this.emit(monitor,...args);
        const list = this._events?.[type];
        if (!list) {
          if (type === "error") unhandled(args[0]);
          return false;
        }
        if (typeof list === "function") {
          const result = apply(list,this,args);
          if (result != null && this[capture]) observe(this,result,type,args);
        } else if (list.length === 2) {
          // @ref LLP 0019.003#3-built-in-identity-and-discovery — snapshot
          // both listeners before either can remove, append or emit again.
          const first = list[0], second = list[1];
          invoke(this,first,type,args);
          invoke(this,second,type,args);
        } else {
          const listeners = list.slice();
          for (let i = 0; i < listeners.length; i++) {
            const result = apply(listeners[i],this,args);
            if (result != null && this[capture]) observe(this,result,type,args);
          }
        }
        return true;
      },
    });
    proto.on = proto.addListener;
    proto.off = proto.removeListener;
    Object.defineProperties(EventEmitter,{
      defaultMaxListeners:{enumerable:true,get:() => limit,set(n) { limit = maxListeners("defaultMaxListeners",n); }},
      captureRejections:{
        enumerable:true,get:() => proto[capture],
        set(value) { proto[capture] = captureFlag("EventEmitter.captureRejections",value); },
      },
      captureRejectionSymbol:{enumerable:true,value:rejection},
      errorMonitor:{enumerable:true,value:monitor},
    });
    return { EventEmitter, iterateEvents };
  };
}

// @ref LLP 0019.003#4-scheduling — events.on and readline have the same
// subscription lifetime. A line iterator yields the first argument directly.
function iterateEvents(emitter, name, {high, low = 1, close = [], onAbort, first = false}) {
  const web = typeof emitter.on !== "function";
  const subscriptions = [], waiters = [];
  let queue = [], head = 0, paused = false, done = false, failed = false, error, abort;
  function listen(type, fn) {
    if (web) emitter.addEventListener(type, fn);
    else emitter.on(type, fn);
    subscriptions.push([type, fn]);
  }
  function put(value) {
    if (done) return;
    if (waiters.length) return waiters.shift().resolve({value, done:false});
    queue.push(value);
    if (!paused && queue.length - head > high) { paused = true; emitter.pause(); }
  }
  function finish() {
    if (done) return;
    done = true;
    for (const [type,fn] of subscriptions) {
      if (web) emitter.removeEventListener(type, fn);
      else emitter.removeListener(type, fn);
    }
    subscriptions.length = 0;
    abort?.[Symbol.dispose]();
    if (paused) { paused = false; emitter.resume(); }
    for (const waiter of waiters) waiter.resolve({done:true, value:undefined});
    waiters.length = 0;
  }
  function fail(err) {
    if (done) return;
    if (waiters.length) waiters.shift().reject(err);
    else { failed = true; error = err; }
    finish();
  }
  listen(name, first ? put : (...args) => put(args));
  if (!web && name !== "error") listen("error", fail);
  for (const type of close) listen(type, finish);
  if (onAbort) abort = onAbort(fail);
  const it = {
    next() {
      if (head < queue.length) {
        const value = queue[head];
        queue[head++] = undefined;
        // A single chunk may contain thousands of lines. Release its
        // consumed prefix without copying all remaining lines on each read.
        if (head === queue.length || (head >= 1024 && head * 2 >= queue.length)) {
          queue = queue.slice(head);
          head = 0;
        }
        if (paused && queue.length - head < low) { paused = false; emitter.resume(); }
        return Promise.resolve({value, done:false});
      }
      if (failed) {
        const reason = error;
        failed = false;
        error = undefined;
        return Promise.reject(reason);
      }
      if (done) return Promise.resolve({done:true, value:undefined});
      return new Promise((resolve, reject) => waiters.push({resolve, reject}));
    },
    return() { finish(); return Promise.resolve({done:true, value:undefined}); },
    throw(err) {
      if (!(err instanceof Error)) throw Object.assign(new TypeError("Invalid EventEmitter.AsyncIterator"),
        {code:"ERR_INVALID_ARG_TYPE"});
      fail(err);
    },
  };
  Object.defineProperties(it, {
    [Symbol.asyncIterator]: {value() { return this; }},
    [Symbol.asyncDispose]: {value:async function() { finish(); }},
    [Symbol.for("nodejs.watermarkData")]: {value:{
      get size() { return queue.length - head; },
      get low() { return low; },
      get high() { return high; },
      get isPaused() { return paused; },
    }},
  });
  return it;
}
