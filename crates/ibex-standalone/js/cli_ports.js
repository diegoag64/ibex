// @ref LLP 0019.003#45-worker-threads — both standalone hosts own ports.
// Starting a thread requires a separate source-only dispatcher.
export function init(ops, handle) {
  const host = ops.messagePort;
  const {modules, proc, EventEmitter, captureCallback} = handle._ctx;
  const {MessageEvent} = globalThis;
  const api = modules["node:worker_threads"];
  const PAIR = 1, POST = 2, RECEIVE = 3, REF = 4, LISTEN = 5, CLOSE = 6;
  const ports = new Map(), owned = new WeakMap();
  function object(value) { return value !== null && (typeof value === "object" || typeof value === "function"); }

  function send(target, value, transfer, spawn) {
    const {fields, ids, buffers, movedPorts, links, files, fileMoves} = pack(value,transfer,false,target,!spawn);
    let result;
    try {
      result = spawn ? spawn(target,fields,ids,buffers,fileMoves,value.env === null) :
        host(POST,target,fields,ids,buffers,fileMoves);
    }
    catch (err) {
      for (const finish of links) finish(false);
      throw err;
    }
    for (const file of files.keys()) handle._ctx.fileHandles.detach(file,false);
    for (const port of movedPorts) release(port);
    for (const finish of links) finish(true);
    if (!spawn && result === false)
      proc.emitWarning("The target port was posted to itself, and the communication channel was lost");
    return result;
  }

  // Active listeners stay reachable even after unref. Sweep a bounded number
  // of idle handles as channels are allocated, without polling an idle VM.
  let sweep;
  function lookup(id) {
    const slot = ports.get(id);
    if (!slot) return;
    const port = slot.active || slot.weak.deref();
    if (!port) { ports.delete(id); host(CLOSE,id); }
    return port;
  }
  function remember(port,id) {
    if (ports.size >= 64) {
      sweep ||= ports.keys();
      for (let n=0; n<4; n++) {
        const next = sweep.next();
        if (next.done) { sweep = undefined; break; }
        lookup(next.value);
      }
    }
    ports.set(id,{weak:new WeakRef(port),active:null});
  }
  handle._ctx.portResources = active => {
    for (const slot of ports.values()) if (slot.active?._ref) active.push("MessagePort");
  };
  function retain(port) {
    const slot = ports.get(owned.get(port));
    if (slot) slot.active = port._ref || port._started || port.listenerCount("close") ? port : null;
  }
  function release(port) {
    ports.delete(owned.get(port));
    owned.delete(port);
    port._ref = false;
    proc.nextTick(() => {
      try { port.emit("close"); } finally { port._deliver.destroy?.(); }
    });
  }
  function receive(port, force) {
    if (!owned.has(port)) return;
    const fields = host(RECEIVE, owned.get(port), force);
    if (fields === null) port.close();
    else if (fields !== undefined) {
      if (force) return {message:decode(fields)};
      const ports = [];
      return {message:decode(fields,ports),ports};
    }
  }
  function receiveMessageOnPort(port) {
    if (!(port instanceof MessagePort))
      throw Object.assign(new TypeError('The "port" argument must be a MessagePort instance'), {code:"ERR_INVALID_ARG_TYPE"});
    return receive(port,true);
  }

  // EventEmitter listeners receive the value. Web listeners receive the
  // corresponding event, with the ordered list of transferred endpoints.
  class PortEvents extends EventEmitter {
    _update(type) {
      if (type === "close" || type === undefined) retain(this);
      if (type !== "message" && type !== undefined) return;
      if (this.listenerCount("message")) {
        if (!this._started) { this.start(); this.ref(); }
      } else if (owned.has(this) && this._started) {
        this._started = false;
        if (this._closing) return this.close();
        host(LISTEN,owned.get(this),false);
        this.unref();
      }
    }
    on(type,fn) { super.on(type,fn); this._update(type); return this; }
    prependListener(type,fn) { super.prependListener(type,fn); this._update(type); return this; }
    off(type,fn) { super.off(type,fn); this._update(type); return this; }
    removeAllListeners(type) { super.removeAllListeners(type); this._update(type); return this; }
    _event(type,data) {
      const ports = this._delivering?.ports || [];
      if (type !== "message" && type !== "messageerror") return {type,detail:data,target:this,currentTarget:this};
      if (typeof MessageEvent !== "function") return {type,data,ports,target:this,currentTarget:this};
      const event = new MessageEvent(type,{data,ports});
      return Object.defineProperties(event,{target:{value:this},currentTarget:{value:this}});
    }
    addEventListener(type,fn,options) {
      if (!fn) return;
      this._listeners ||= new Map();
      let listeners = this._listeners.get(type);
      if (!listeners) this._listeners.set(type,listeners = new Map());
      if (listeners.has(fn)) return;
      const listener = data => {
        if (options?.once) this.removeEventListener(type,fn);
        const event = this._event(type,data);
        if (typeof fn === "function") fn.call(this,event);
        else fn.handleEvent(event);
      };
      listeners.set(fn,listener);
      this.on(type,listener);
    }
    removeEventListener(type,fn) {
      const listeners = this._listeners?.get(type);
      if (listeners?.has(fn)) {
        this.off(type,listeners.get(fn));
        listeners.delete(fn);
      }
    }
    _setHandler(type,fn) {
      const previous = this["_on" + type];
      if (previous) this.off(type,previous);
      const handler = typeof fn === "function" ? data => fn.call(this,this._event(type,data)) : null;
      this["_on" + type] = handler;
      if (handler) {
        handler.original = fn;
        this.on(type,handler);
      }
    }
  }
  for (const [alias,name] of [["addListener","on"],["removeListener","off"]])
    Object.defineProperty(PortEvents.prototype,alias,Object.getOwnPropertyDescriptor(PortEvents.prototype,name));

  function transferList(value) {
    if (value == null) return;
    const options = typeof value === "object" && value[Symbol.iterator] === undefined;
    const list = options ? value.transfer : value;
    if (list === undefined || Array.isArray(list)) return list;
    if (list && typeof list === "object" && typeof list[Symbol.iterator] === "function") {
      const iterator = list[Symbol.iterator]();
      if (typeof iterator?.next === "function") return {[Symbol.iterator]() { return iterator; }};
    }
    const arg = options ? "options.transfer" : "transferList";
    throw Object.assign(new TypeError("Optional " + arg + " argument must be an iterable"),{code:"ERR_INVALID_ARG_TYPE"});
  }

  // The public constructor always rejects calls. Only the host can supply
  // a port ID, including when reconstructing a transferred endpoint.
  function MessagePort() {
    throw Object.assign(new TypeError("Constructor cannot be called"),{code:"ERR_CONSTRUCT_CALL_INVALID"});
  }
  class Port extends PortEvents {
    constructor(id) {
      super();
      owned.set(this,id);
      this._ref = this._started = false;
      this._deliver = captureCallback(() => {
        let result;
        try { result = receive(this,false); }
        catch (err) { this.emit("messageerror",err); return; }
        if (!result) return;
        this._delivering = result;
        try { this.emit("message",result.message); }
        finally { this._delivering = undefined; }
      },"MESSAGEPORT",true,this);
      remember(this,id);
    }
    [Symbol.for("nodejs.util.inspect.custom")](depth,options,inspect) {
      const fields = owned.has(this) ? {active:true,refed:this._ref} : {active:false};
      return "MessagePort [EventTarget] " + inspect(fields,options);
    }
    postMessage(value, transfer) {
      if (this._closing) return;
      send(owned.get(this),value,transferList(transfer));
    }
    ref() { if (owned.has(this)) { this._ref = true; retain(this); host(REF,owned.get(this),true); } }
    unref() { this._ref = false; retain(this); if (owned.has(this)) host(REF,owned.get(this),false); }
    hasRef() { return this._ref; }
    start() {
      if (owned.has(this) && !this._started) {
        this._started = true;
        retain(this);
        host(LISTEN,owned.get(this),true);
      }
    }
    set onmessage(fn) { this._setHandler("message",fn); }
    get onmessage() { return this._onmessage?.original ?? null; }
    set onmessageerror(fn) { this._setHandler("messageerror",fn); }
    get onmessageerror() { return this._onmessageerror?.original ?? null; }
    close(cb) {
      if (cb) this.once("close",cb);
      if (owned.has(this)) {
        if (host(CLOSE,owned.get(this),!!this._delivering && this._started)) {
          this._closing = true;
          return;
        }
        release(this);
      }
    }
  }
  MessagePort.prototype = Port.prototype;
  Object.defineProperty(Port.prototype,"constructor",{value:MessagePort,configurable:true,writable:true});
  Object.setPrototypeOf(MessagePort,PortEvents);
  // @ref LLP 0019.003#44-child-processes — only a child IPC send needs a
  // property snapshot. Keep EventEmitter and port state in this process.
  const portState = new Set(["_events","_eventsCount","_maxListeners","_listeners",
    "_closing","_delivering","_deliver","_ref","_started","_onmessage","_onmessageerror"]);
  handle._ctx.ipcPortSnapshot = port => {
    if (!(port instanceof MessagePort)) return;
    const copy = {};
    for (const key of Object.keys(port)) {
      if (portState.has(key) || !Object.hasOwn(port,key)) continue;
      Object.defineProperty(copy,key,{value:port[key],enumerable:true});
    }
    return copy;
  };
  const {pack, decode, untransferable, uncloneable, errors} = handle._ctx.attachPorts({
    MessagePort, owned, create: id => new Port(id), channel: () => new MessageChannel(),
    // Local clones retain the same inbox without sending a packet to it.
    move(port, used) {
      const id = owned.get(port);
      if (!used) host(CLOSE,id);
      else {
        host(LISTEN,id,false);
        host(REF,id,false);
      }
      release(port);
    }
  });
  delete handle._ctx.attachPorts;
  function MessageChannel() {
    if (!new.target) throw Object.assign(new TypeError("Cannot call constructor without `new`"),
      {code:"ERR_CONSTRUCT_CALL_REQUIRED"});
    const id = host(PAIR);
    this.port1 = new Port(id);
    this.port2 = new Port(id+1);
  }

  handle.onPortEvent = handle._ctx.turn(id => lookup(id)?._deliver());
  handle._ctx.portBridge = {send, decode, errors, owned, MessageChannel, receiveMessageOnPort};
  Object.assign(api,{MessagePort,MessageChannel,receiveMessageOnPort,
    markAsUncloneable(x) { if (object(x)) uncloneable.add(x); },
    markAsUntransferable(x) { if (object(x)) untransferable.add(x); },
    isMarkedAsUntransferable(x) { return object(x) && untransferable.has(x); },
  });
  for (const ctor of [MessageChannel, MessagePort])
    Object.defineProperty(globalThis,ctor.name,{value:ctor,writable:true,configurable:true});
}
