// @ref LLP 0019.003#46-test-runner — each context owns its patches.
// Restore descriptors in reverse order, including stacked and inherited methods.
export function init(host, handle) {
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

  class MockTracker {
    constructor() { this._mocks = []; }
    restoreAll() {
      for (let i = this._mocks.length-1; i >= 0; --i) this._mocks[i].restore();
    }
    reset() { this.restoreAll(); this._mocks.length = 0; }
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
  handle._ctx.mockTracker = () => new MockTracker();
}
