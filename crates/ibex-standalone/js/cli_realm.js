// @ref LLP 0019.003#63-script-contexts — this side runs in a fresh VM.
// The parent supplies only serialized data. No CLI modules enter this realm.
export function init(codec,rpc,connect,strings,inspect,kindOf,clone,language) {
  const {DOMException,Error,TypeError,Object,ArrayBuffer} = globalThis;
  const detach = ArrayBuffer.prototype.transfer;
  const controls = new WeakMap(), owned = new WeakMap();
  let next = 0;
  function control(port) {
    const fn = controls.get(port);
    if (!fn) throw Object.assign(new TypeError("Invalid receiver"),{code:"ERR_INVALID_THIS"});
    return fn;
  }
  // @ref LLP 0019.003#45-worker-threads — a moved port has ordinary
  // handler properties. Assigning one does not start message delivery.
  class HandleWrap {
    close(cb) { control(this)("close",cb); }
    ref() { control(this)("ref"); }
    unref() { control(this)("unref"); }
    hasRef() { return control(this)("hasRef"); }
  }
  class MessagePort extends HandleWrap {
    constructor() {
      throw Object.assign(new TypeError("Constructor cannot be called"),{code:"ERR_CONSTRUCT_CALL_INVALID"});
    }
    start() { control(this)("start"); }
    postMessage(value,options) {
      const send = control(this);
      try {
        // Forward a caller-owned payload to its own clone implementation.
        if (values.remote(value) || values.remote(options)) return send("post",value,options);
        const packet = pack(value,transferList(options),false,owned.get(this),false);
        values.post(send,packet);
        for (const item of packet.buffers) detach.call(item);
        for (const port of packet.movedPorts) owned.delete(port);
      }
      catch (err) {
        if (err instanceof DOMException) throw err;
        if (err?.name === "DataCloneError") throw new DOMException(err.message,err.name);
        throw err;
      }
    }
  }
  const {decode,pack,transferList} = clone(kindOf,MessagePort,owned);
  class MessageEvent {
    constructor(data,target,type,ports) {
      this.data = data;
      this.target = target;
      this.type = type;
      this.ports = ports;
    }
  }
  const ports = {
    create(fn) {
      const port = Object.create(MessagePort.prototype);
      controls.set(port,fn);
      owned.set(port,++next);
      return port;
    },
    receive(port,endpoints,fields,force) {
      const transferred = [];
      let data, type = "message";
      try {
        if (fields === false) throw new Error();
        data = decode(fields,transferred,endpoints);
      } catch {
        for (const p of endpoints.values()) control(p)("close");
        transferred.length = 0;
        type = "messageerror";
        data = Object.assign(new Error("A message object could not be deserialized successfully in the target vm.Context"),
          {code:"ERR_MESSAGE_TARGET_CONTEXT_UNAVAILABLE"});
        if (force) throw data;
      }
      if (force) return data;
      const handler = port["on"+type];
      if (typeof handler === "function") handler.call(port,new MessageEvent(data,port,type,transferred));
    }
  };
  if (!strings) {
    const Denied = EvalError;
    globalThis.eval = {
      eval(_value) {
        throw new Denied("Code generation from strings disallowed for this context");
      }
    }.eval;
  }
  const {serialize,deserialize} = codec;
  // The private serializer already holds its codecs. A fresh node:vm
  // global exposes language intrinsics and console, without host APIs.
  for (const k of ["queueMicrotask","structuredClone","print","__ibex_now_ms","DOMException","TextEncoder","TextDecoder",
                   "atob","btoa","Headers","URLSearchParams","URL","Event","CustomEvent","EventTarget",
                   "AbortSignal","AbortController","Performance","performance"])
    Reflect.deleteProperty(globalThis,k);
  for (const k of ["console","Intl"])
    if (Object.hasOwn(globalThis,k)) Object.defineProperty(globalThis,k,{enumerable:false});
  const values = connect(globalThis,true,operation => {
    const response = rpc(serialize([values.changes(),operation]));
    return values.receive(deserialize(response));
  },inspect,kindOf,ports);
  // An indirect eval belongs to the realm. A script may have chosen a
  // different callback, and its closures must retain that choice.
  function importer(ref) {
    const load = values.decode(ref);
    return async (spec,opts) => load(`${spec}`,opts);
  }
  let evalImport;
  return function bridge(op,data,thrown) {
    if (op === 2) return evalImport;
    if (op === 1)
      return serialize([thrown,values.encode(data),thrown ? data?.code : undefined,values.changes()]);
    const [changes,operation,scriptLoader,evalLoader,scheduleGC] = deserialize(data);
    if (scheduleGC) language.scheduleGC = values.decode(scheduleGC);
    evalImport ??= importer(evalLoader);
    values.update(changes);
    if (operation) return serialize(values.invoke(operation));
    if (scriptLoader) return importer(scriptLoader);
  };
}
