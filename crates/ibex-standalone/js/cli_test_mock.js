// @ref LLP 0019.003#46-test-runner — each context owns its patches.
// Restore descriptors in reverse order, including stacked and inherited methods.
export function init(host, listenerAccess) {
  listenerAccess.installNodeEvents();
  let releaseDeadline;
  const NativeDate = Date;
  let datePrototype;
  let ctx, signalTimeout = AbortSignal.timeout;
  // Select the clock privately. AbortSignal itself stays frozen in lockdown.
  Object.defineProperty(AbortSignal,"timeout",{configurable:true,get:() => signalTimeout});
  const invalid = (message,code = "ERR_INVALID_ARG_TYPE") => Object.assign(new TypeError(message),{code});
  const valueError = message => invalid(message,"ERR_INVALID_ARG_VALUE");
  function descriptor(object,key) {
    if (object == null || !["object","function"].includes(typeof object)) throw invalid("Expected an object");
    if (typeof key !== "string" && typeof key !== "symbol")
      throw invalid('The "methodName" argument must be one of type string or symbol');
    for (let owner = object; owner; owner = Object.getPrototypeOf(owner)) {
      const desc = Object.getOwnPropertyDescriptor(owner,key);
      if (desc) return desc;
    }
    throw valueError("Property " + String(key) + " does not exist");
  }
  function replace(object,key,desc,inherited) {
    const own = Object.getOwnPropertyDescriptor(object,key) || inherited;
    if (own && !own.configurable && !own.writable) throw TypeError("Cannot redefine property: " + String(key));
    Object.defineProperty(object,key,desc);
    let live = true;
    return () => {
      if (!live) return;
      if (own) Object.defineProperty(object,key,own);
      else delete object[key];
      live = false;
    };
  }
  function index(name,i,min) {
    if (!Number.isInteger(i) || i < min) throw Object.assign(
      new RangeError('The value of "' + name + '" is out of range. It must be >= ' + min), {code:"ERR_OUT_OF_RANGE"});
  }
  function mockFunction(original, implementation, options, patch) {
    const {times = Infinity} = options;
    if (typeof times !== "number") throw invalid('The "options.times" property must be of type number');
    if (times !== Infinity) index("options.times",times,1);
    if (typeof original !== "function" || typeof implementation !== "function") throw invalid("Expected a function");
    const calls = [], once = new Map();
    let restore;
    const mock = {
      get calls() { return calls.slice(); },
      callCount() { return calls.length; },
      resetCalls() { calls.length = 0; },
      restore() { implementation = original; once.clear(); restore?.(); },
      mockImplementation(fn) {
        if (typeof fn !== "function") throw invalid("Expected a function");
        implementation = fn;
      },
      mockImplementationOnce(fn, i = calls.length) {
        if (typeof fn !== "function") throw invalid("Expected a function");
        index("onCall",i,calls.length);
        once.set(i,fn);
      }
    };
    function invoke(receiver,args,target) {
      const i = calls.length;
      const fn = once.get(i) || implementation;
      once.delete(i);
      const call = {arguments:args,error:undefined,result:undefined,target,this:receiver,stack:new Error()};
      calls.push(call);
      if (calls.length === times) mock.restore();
      try {
        if (target) call.this = call.result = Reflect.construct(fn,args,target);
        else call.result = Reflect.apply(fn,receiver,args);
        return call.result;
      } catch (err) { call.error = err; throw err; }
    }
    const proxy = new Proxy(original,{
      get(fn,key,receiver) { return key === "mock" ? mock : Reflect.get(fn,key,receiver); },
      apply(fn,receiver,args) { return invoke(receiver,args); },
      construct(fn,args,newTarget) { return invoke(undefined,args,newTarget === proxy ? fn : newTarget); }
    });
    if (patch) restore = patch(proxy);
    return proxy;
  }

  const supported = ["setTimeout","setInterval","setImmediate","Date","scheduler.wait","AbortSignal.timeout"];
  const clocks = new WeakMap();
  const stateError = message => Object.assign(new Error(message),{code:"ERR_INVALID_STATE"});
  function enabled(tracker) {
    const clock = clocks.get(tracker);
    if (!clock) throw stateError("Invalid state: You should enable MockTimers first by calling the .enable function");
    return clock;
  }
  function time(value) {
    if (typeof value !== "number") throw invalid('The "time" argument must be of type number');
    if (!(value >= 0)) throw valueError("Expected a non-negative time");
    return value;
  }
  function dateFor(clock) {
    function Date(...args) {
      if (!new.target) return new NativeDate(clock.now).toString();
      return Reflect.construct(NativeDate,args.length ? args : [clock.now],new.target);
    }
    Date.prototype = datePrototype;
    Object.defineProperties(Date,{
      length:{value:7,configurable:true},
      now:{value:() => clock.now,configurable:true,writable:true},
      parse:{value:NativeDate.parse,configurable:true,writable:true},
      UTC:{value:NativeDate.UTC,configurable:true,writable:true},
      toString:{value:() => NativeDate.toString(),configurable:true,writable:true},
      isMock:{value:true}
    });
    return Date;
  }
  function deadline(deliver, mock) {
    return () => deliver(mock ? undefined :
      new DOMException("The operation was aborted due to timeout","TimeoutError"));
  }
  function timeoutFor(schedule, mock) {
    return function timeout(delay) {
      if (typeof delay !== "number") throw invalid('The "delay" argument must be of type number');
      if (!Number.isInteger(delay) || delay < 0 || delay > 0xffffffff)
        throw Object.assign(new RangeError("Invalid timeout"),{code:"ERR_OUT_OF_RANGE"});
      const {signal,deliver} = listenerAccess.follow();
      const timer = schedule(deadline(deliver,mock),delay).unref();
      releaseDeadline.register(signal,new WeakRef(timer));
      return signal;
    };
  }

  // A stable, indexed min-heap keeps both cancellation and rescheduling
  // logarithmic. A callback may cancel itself or change the next deadline.
  function timerQueue(clock) {
    let nextId = 0;
    const heap = clock.heap;
    const earlier = (a,b) => a.runAt < b.runAt || (a.runAt === b.runAt && a.id < b.id);
    function put(i,timer) {
      heap[i] = timer;
      timer.priorityQueuePosition = i;
    }
    function insert(i,timer) {
      while (i > 0) {
        const parent = (i-1) >>> 1;
        if (!earlier(timer,heap[parent])) break;
        put(i,heap[parent]);
        i = parent;
      }
      put(i,timer);
    }
    function clear(timer) {
      if (!timer) return;
      let i = timer.priorityQueuePosition;
      if (heap[i] !== timer) return;
      const last = heap.pop();
      timer.priorityQueuePosition = -1;
      if (timer === last) return;
      while (2*i+1 < heap.length) {
        let child = 2*i+1;
        if (child+1 < heap.length && earlier(heap[child+1],heap[child])) child++;
        if (!earlier(heap[child],last)) break;
        put(i,heap[child]);
        i = child;
      }
      insert(i,last);
    }
    class Timeout {
      constructor(callback,delay,args,interval) {
        this.id = ++nextId;
        this.callback = callback;
        this.runAt = clock.now + delay;
        this.interval = interval;
        this.args = args;
        insert(heap.length,this);
      }
      hasRef() { return true; }
      ref() { return this; }
      unref() { return this; }
      refresh() { return this; }
      close() { clear(this); return this; }
      [Symbol.dispose]() { clear(this); }
    }
    function duration(delay,min) {
      const n = Number(delay);
      return n >= min && n <= 0x7fffffff ? n : 1;
    }
    clock.drain = () => {
      while (heap.length && heap[0].runAt <= clock.now) {
        const timer = heap[0];
        clear(timer);
        if (timer.interval !== undefined) {
          const next = timer.runAt + timer.interval;
          if (next > timer.runAt) {
            timer.runAt = next;
            insert(heap.length,timer);
          }
        }
        Reflect.apply(timer.callback,undefined,timer.args);
      }
    };
    return {
      setImmediate(callback,...args) { return new Timeout(callback,-1,args); },
      setTimeout(callback,delay,...args) { return new Timeout(callback,duration(delay,0),args); },
      setInterval(callback,delay,...args) {
        const interval = duration(delay,1);
        return new Timeout(callback,interval,args,interval);
      },
      clearTimeout:clear,clearImmediate:clear,clearInterval:clear
    };
  }
  class MockTimers {
    enable(options = {}) {
      if (clocks.has(this)) throw stateError("Invalid state: MockTimers is already enabled!");
      const apis = options.apis ?? supported;
      if (!Array.isArray(apis)) throw invalid('The "options.apis" property must be an Array');
      for (const api of apis) {
        if (typeof api !== "string") throw invalid("Expected timer names to be strings");
        if (!supported.includes(api)) throw valueError("Unsupported timer " + api);
        if (api === "Date" && globalThis.Date.isMock) throw stateError("Date is already mocked");
      }
      const now = options.now ?? 0;
      const clock = {now:now instanceof NativeDate ? now.getTime() : time(now),heap:[],undo:[]};
      const timers = ctx.modules["node:timers"];
      const fake = timerQueue(clock);
      const promises = ctx.timerPromises(fake);
      function patch(object,key,value) {
        const enumerable = Object.getOwnPropertyDescriptor(object,key)?.enumerable ?? false;
        clock.undo.push(replace(object,key,{value,enumerable,writable:true,configurable:true}));
      }
      clocks.set(this,clock);
      try {
        for (const api of new Set(apis)) {
          if (api === "Date") patch(globalThis,"Date",dateFor(clock));
          else if (api === "AbortSignal.timeout") {
            const original = signalTimeout;
            clock.undo.push(() => { signalTimeout = original; });
            signalTimeout = timeoutFor(fake.setTimeout,true);
          } else if (api === "scheduler.wait") {
            patch(timers.promises.scheduler,"wait",(delay,options) => promises.setTimeout(delay,undefined,options));
          } else {
            const cancel = "clear" + api.slice(3);
            for (const target of [globalThis,timers]) {
              patch(target,api,fake[api]);
              patch(target,cancel,fake[cancel]);
            }
            patch(timers.promises,api,promises[api]);
          }
        }
      } catch (err) { this.reset(); throw err; }
    }
    tick(delta = 1) {
      const clock = enabled(this);
      clock.now += time(Number(delta));
      clock.drain();
    }
    setTime(now = 0) { enabled(this).now = time(now); }
    runAll() {
      const clock = enabled(this);
      for (const timer of clock.heap) clock.now = Math.max(clock.now,timer.runAt);
      clock.drain();
    }
    reset() {
      const clock = clocks.get(this);
      if (!clock) return;
      clocks.delete(this);
      clock.heap.length = 0;
      while (clock.undo.length) clock.undo.pop()();
    }
    [Symbol.dispose]() { this.reset(); }
  }

  class MockTracker {
    constructor() { this._mocks = []; }
    restoreAll() {
      for (let i = this._mocks.length-1; i >= 0; --i) this._mocks[i].restore();
    }
    get timers() { return this._timers ??= new MockTimers(); }
    reset() { this.restoreAll(); this._mocks.length = 0; this._timers?.reset(); }
    [Symbol.dispose]() { this.reset(); }
    fn(original, implementation, options = {}) {
      if (original && typeof original === "object") { options = original; original = undefined; }
      if (implementation && typeof implementation === "object") { options = implementation; implementation = undefined; }
      if (original === undefined) original = function() {};
      const proxy = mockFunction(original,implementation === undefined ? original : implementation,options);
      this._mocks.push(proxy.mock);
      return proxy;
    }
    method(object,key,implementation,options = {}) {
      if (implementation && typeof implementation === "object") { options = implementation; implementation = undefined; }
      if (options.getter && options.setter)
        throw valueError("The property 'options.setter' cannot be used with 'options.getter'");
      const field = options.getter ? "get" : options.setter ? "set" : "value";
      const desc = descriptor(object,key);
      const original = desc[field];
      if (typeof original !== "function") throw valueError("The argument 'methodName' must be a method");
      const proxy = mockFunction(original,implementation === undefined ? original : implementation,options,
        fn => replace(object,key,{...desc,[field]:fn},desc));
      this._mocks.push(proxy.mock);
      return proxy;
    }
    _accessor(kind,object,key,fn,options) {
      if (fn && typeof fn === "object") { options = fn; fn = undefined; }
      if (options?.[kind] === false) throw valueError("The property 'options." + kind + "' cannot be false");
      return this.method(object,key,fn,{...options,[kind]:true});
    }
    getter(...args) { return this._accessor("getter",...args); }
    setter(...args) { return this._accessor("setter",...args); }
    property(object,key,...values) {
      const desc = descriptor(object,key);
      if (!Object.hasOwn(desc,"value")) throw valueError("Expected a data property");
      let current = values.length ? values[0] : desc.value;
      const accesses = [], once = new Map();
      function set(value) {
        if (!desc.writable) throw valueError("Cannot assign to a read-only property");
        current = value;
        accesses.push({type:"set",value});
      }
      const restore = replace(object,key,{
        enumerable:desc.enumerable,configurable:true,set,
        get() {
          const i = accesses.length;
          const value = once.has(i) ? once.get(i) : current;
          once.delete(i);
          accesses.push({type:"get",value});
          return value;
        }
      });
      const mock = {
        get accesses() { return accesses.slice(); },
        accessCount() { return accesses.length; },
        resetAccesses() { accesses.length = 0; },
        restore, mockImplementation:set,
        mockImplementationOnce(value,i = accesses.length) {
          index("onAccess",i,accesses.length);
          once.set(i,value);
        }
      };
      this._mocks.push(mock);
      return {mock};
    }
  }
  host.installMocks = context => {
    ctx = context;
    releaseDeadline = new FinalizationRegistry(weak => weak.deref()?.[Symbol.dispose]());
    // Keep instanceof working across a clock swap in a source realm.
    datePrototype = Date.prototype;
    signalTimeout = timeoutFor(ctx.modules["node:timers"].setTimeout,false);
    ctx.mockTracker = () => new MockTracker();
  };
}
