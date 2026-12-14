// @ref LLP 0019.003#63-script-contexts — this side runs in a fresh VM.
// The parent supplies only serialized data. No CLI modules enter this realm.
export function init(codec,rpc) {
  const {serialize, deserialize} = codec;
  const baseline = new Set(Object.getOwnPropertyNames(globalThis));
  const functions = [], ids = new Map();
  const hosts = new Map(), refs = new WeakMap();
  let previous = new Set();
  function encode(value) {
    if (value === globalThis) return ["global"];
    if (refs.has(value)) return ["host",refs.get(value)];
    if (typeof value !== "function") return ["value",value];
    if (!ids.has(value)) {
      ids.set(value, functions.length);
      functions.push(value);
    }
    return ["function",ids.get(value),value.name,value.length];
  }
  function decode([kind,id,type]) {
    if (kind === "global") return globalThis;
    if (kind === "function") return functions[id];
    if (kind === "value") return id;
    if (hosts.has(id)) return hosts.get(id);
    function request(op,key,receiver,params) {
      const [failed,value,code] = deserialize(rpc(serialize([id,op,key,receiver,params])));
      if (failed) {
        if (code !== undefined && value instanceof Error) value.code = code;
        throw value;
      }
      return decode(value);
    }
    const target = type === "function" ? function() {} : type === "array" ? [] : {};
    const handler = {
      get(t,k,r) { return typeof k === "symbol" ? Reflect.get(t,k,r) : request("get",k); },
      set(t,k,v) { return typeof k === "symbol" ? Reflect.set(t,k,v) : request("set",k,encode(v)); },
      has(t,k) { return typeof k === "symbol" ? Reflect.has(t,k) : request("has",k); },
      deleteProperty(t,k) { return typeof k === "symbol" ? Reflect.deleteProperty(t,k) : request("delete",k); },
      apply(t,self,args) { return request("apply",null,encode(self),args.map(encode)); },
      construct(t,args) { return request("construct",null,null,args.map(encode)); },
      ownKeys(t) { return [...new Set([...Reflect.ownKeys(t),...request("keys")])]; },
      getOwnPropertyDescriptor(t,k) {
        return Object.getOwnPropertyDescriptor(t,k) || (typeof k === "string" && request("has",k) ?
          {value:request("get",k),enumerable:true,writable:true,configurable:true} : undefined);
      }
    };
    const proxy = new Proxy(target,handler);
    hosts.set(id,proxy);
    refs.set(proxy,id);
    return proxy;
  }
  function finish(value,thrown) {
    const globals = Object.create(null);
    const deleted = [];
    for (const key of previous) if (!Object.hasOwn(globalThis,key)) deleted.push(key);
    for (const key of Object.getOwnPropertyNames(globalThis)) {
      if (baseline.has(key) && !previous.has(key)) continue;
      const d = Object.getOwnPropertyDescriptor(globalThis,key);
      globals[key] = [encode(globalThis[key]),d.enumerable,d.writable ?? !!d.set,d.configurable];
    }
    previous = new Set(Object.keys(globals));
    return serialize([encode(value),thrown,globals,deleted,thrown ? value?.code : undefined]);
  }
  return function bridge(op,data,thrown) {
    if (op === 1) return finish(data,thrown);
    const [globals,deleted,call] = deserialize(data);
    for (const key of deleted) {
      delete globalThis[key];
      previous.delete(key);
    }
    for (const key of Object.keys(globals)) {
      const [entry,enumerable,writable,configurable] = globals[key];
      const value = decode(entry);
      const d = Object.getOwnPropertyDescriptor(globalThis,key);
      if (!d || !Object.is(d.value,value) || d.enumerable !== enumerable ||
          d.writable !== writable || d.configurable !== configurable)
        Object.defineProperty(globalThis,key,{value,enumerable,writable,configurable});
      previous.add(key);
    }
    if (call) {
      let value, failed = false;
      try { value = Reflect.apply(functions[call[0]],decode(call[1]),call[2].map(decode)); }
      catch (e) { value = e; failed = true; }
      return finish(value,failed);
    }
  };
}
