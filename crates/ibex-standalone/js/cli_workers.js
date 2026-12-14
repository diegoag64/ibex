// @ref LLP 0019.003#45-worker-threads — only the native source host installs this module.
export function init(host, handle) {
  const {modules, proc, EventEmitter, bindContext} = handle._ctx;
  const api = modules["node:worker_threads"];
  const THREAD = 0, PAIR = 1, POST = 2, RECEIVE = 3, REF = 4, LISTEN = 5, CLOSE = 6;
  const SPAWN = 7, INITIAL = 8, KEEP = 9, STOP = 10, ARGV = 11, WAIT = 12;
  const ports = new Map(), workers = new Map();
  const owned = new WeakMap(), key = Symbol("MessagePort");
  const uncloneable = new WeakSet(), untransferable = new WeakSet();
  let environment = new Map();
  function cloneError(message) { return new DOMException(message, "DataCloneError"); }
  function object(value) { return value !== null && (typeof value === "object" || typeof value === "function"); }

  // One flat stream of scalars and buffer owners. Assign a graph index before
  // visiting children so references can point back to their enclosing object.
  const UNDEFINED=0, NULL=1, BOOL=2, NUMBER=3, TEXT=4, BIG=5, BACK=6,
    ARRAY=7, RECORD=8, MAP=9, SET=10, DATE=11, REGEXP=12, ERROR=13, BINARY=14, VIEW=15, PORT=16;
  function send(op, target, value, transfer) {
    const fields = [], ids = [], buffers = [], seen = new Map(), moved = new Set();
    for (const item of transfer || []) {
      if (moved.has(item)) throw cloneError("Transfer list contains duplicate " +
        (item instanceof MessagePort ? "MessagePort" : "ArrayBuffer"));
      if (untransferable.has(item)) throw cloneError("Cannot transfer object of unsupported type");
      if (item instanceof MessagePort) {
        if (!owned.has(item)) throw cloneError("MessagePort in transfer list is already detached");
        const id = owned.get(item);
        if (id === target) throw cloneError("Transfer list contains source port");
        ids.push(id);
      } else if (item instanceof ArrayBuffer) {
        try { new Uint8Array(item); }
        catch { throw cloneError("Cannot transfer object of unsupported type"); }
        buffers.push(item);
      } else throw cloneError("Found invalid object in transferList");
      moved.add(item);
    }
    function encode(x) {
      if (x === undefined) return fields.push(UNDEFINED);
      if (x === null) return fields.push(NULL);
      if (typeof x === "boolean") return fields.push(BOOL, x ? 1 : 0);
      if (typeof x === "number") return fields.push(NUMBER, x);
      if (typeof x === "string") return fields.push(TEXT, x);
      if (typeof x === "bigint") return fields.push(BIG, String(x));
      if (typeof x !== "object" || uncloneable.has(x) || x instanceof Promise ||
          x instanceof WeakMap || x instanceof WeakSet || x instanceof WeakRef)
        throw cloneError("Value could not be cloned");
      if (seen.has(x)) return fields.push(BACK, seen.get(x));
      seen.set(x, seen.size);
      if (x instanceof MessagePort) {
        if (!moved.has(x)) throw cloneError("MessagePort is missing from transferList");
        fields.push(PORT, owned.get(x));
      } else if (x instanceof SharedArrayBuffer || x instanceof ArrayBuffer) {
        fields.push(BINARY, x);
      } else if (ArrayBuffer.isView(x)) {
        const name = handle._ctx.viewType.call(x) ?? "DataView";
        fields.push(VIEW, name, x.byteOffset, name === "DataView" ? x.byteLength : x.length);
        encode(x.buffer);
      } else if (x instanceof Map) {
        fields.push(MAP, x.size);
        for (const [k,v] of x) { encode(k); encode(v); }
      } else if (x instanceof Set) {
        fields.push(SET, x.size);
        for (const v of x) encode(v);
      } else if (x instanceof Date) fields.push(DATE, x.getTime());
      else if (x instanceof RegExp) fields.push(REGEXP, x.source, x.flags);
      else if (x instanceof Error) {
        fields.push(ERROR, String(x.name), String(x.message), String(x.stack || ""), "cause" in x ? 1 : 0);
        if ("cause" in x) encode(x.cause);
      } else {
        if (Array.isArray(x)) fields.push(ARRAY,x.length);
        else fields.push(RECORD);
        const keys = Object.keys(x);
        fields.push(keys.length);
        for (const k of keys) { fields.push(k); encode(x[k]); }
      }
    }
    encode(value);
    const result = host(op, target, fields, ids, buffers);
    for (const port of moved) {
      if (owned.has(port)) release(port);
    }
    return result;
  }

  const views = {DataView, Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array,
    Int32Array, Uint32Array, Float16Array, Float32Array, Float64Array,
    BigInt64Array:globalThis.BigInt64Array, BigUint64Array:globalThis.BigUint64Array};
  const errors = {Error, TypeError, RangeError, ReferenceError, SyntaxError, URIError, EvalError};
  function decode(fields) {
    let i = 0;
    const refs = [];
    function read() {
      const tag = fields[i++];
      switch (tag) {
        case UNDEFINED: return undefined;
        case NULL: return null;
        case BOOL: return !!fields[i++];
        case NUMBER: case TEXT: return fields[i++];
        case BIG: return BigInt(fields[i++]);
        case BACK: return refs[fields[i++]];
      }
      const index = refs.length;
      refs.push(null);
      let out;
      if (tag === BINARY) out = fields[i++];
      else if (tag === PORT) out = new MessagePort(key, fields[i++]);
      else if (tag === VIEW) {
        const type = fields[i++], offset = fields[i++], length = fields[i++];
        if (!Object.hasOwn(views,type)) throw cloneError("Invalid view type");
        out = new views[type](read(), offset, length);
      } else if (tag === DATE) out = new Date(fields[i++]);
      else if (tag === REGEXP) out = new RegExp(fields[i++],fields[i++]);
      else if (tag === ERROR) {
        const name = fields[i++], Ctor = Object.hasOwn(errors,name) ? errors[name] : Error;
        refs[index] = out = new Ctor(fields[i++]);
        out.stack = fields[i++];
        if (fields[i++]) out.cause = read();
      } else {
        refs[index] = out = tag === ARRAY ? new Array(fields[i++]) : tag === MAP ? new Map()
          : tag === SET ? new Set() : {};
        const size = fields[i++];
        for (let n = 0; n < size; n++) {
          if (tag === MAP) out.set(read(), read());
          else if (tag === SET) out.add(read());
          else {
            const k = fields[i++], value = read();
            Object.defineProperty(out,k,{value,enumerable:true,writable:true,configurable:true});
          }
        }
      }
      return refs[index] = out;
    }
    return read();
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
  function retain(port) {
    const slot = ports.get(owned.get(port));
    if (slot) slot.active = port._ref || port._started || port.listenerCount("close") ? port : null;
  }
  function release(port) {
    ports.delete(owned.get(port));
    owned.delete(port);
    port._ref = false;
    proc.nextTick(() => port.emit("close"));
  }
  function receive(port, force) {
    if (!owned.has(port)) return;
    const fields = host(RECEIVE, owned.get(port), force);
    if (fields === null) port.close();
    else if (fields !== undefined) return {message:decode(fields)};
  }
  function receiveMessageOnPort(port) {
    if (!(port instanceof MessagePort))
      throw Object.assign(new TypeError('The "port" argument must be a MessagePort instance'), {code:"ERR_INVALID_ARG_TYPE"});
    return receive(port,true);
  }

  class MessagePort extends EventEmitter {
    constructor(token,id) {
      super();
      if (token !== key) throw new TypeError("Illegal constructor");
      owned.set(this,id);
      this._ref = this._started = false;
      this._deliver = bindContext(() => {
        let result;
        try { result = receive(this,false); }
        catch (err) { this.emit("messageerror",err); return; }
        if (result) this.emit("message",result.message);
      });
      remember(this,id);
    }
    postMessage(value, transfer) {
      const list = transfer && typeof transfer[Symbol.iterator] !== "function" ? transfer.transfer : transfer;
      send(POST,owned.get(this),value,list);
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
    _update(type) {
      if (type === "close" || type === undefined) retain(this);
      if (type !== "message" && type !== undefined) return;
      if (this.listenerCount("message")) {
        if (!this._started) { this.start(); this.ref(); }
      } else if (owned.has(this) && this._started) {
        this._started = false;
        host(LISTEN,owned.get(this),false);
        this.unref();
      }
    }
    on(type,fn) { super.on(type,fn); this._update(type); return this; }
    prependListener(type,fn) { super.prependListener(type,fn); this._update(type); return this; }
    off(type,fn) { super.off(type,fn); this._update(type); return this; }
    removeAllListeners(type) { super.removeAllListeners(type); this._update(type); return this; }
    addEventListener(type,fn,options) {
      if (!fn) return;
      this._listeners ||= new Map();
      let listeners = this._listeners.get(type);
      if (!listeners) this._listeners.set(type,listeners = new Map());
      if (listeners.has(fn)) return;
      const listener = data => {
        if (options?.once) this.removeEventListener(type,fn);
        const event = {type,data,target:this,currentTarget:this};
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
    set onmessage(fn) {
      if (this._web) this.off("message",this._web);
      this._handler = typeof fn === "function" ? fn : null;
      if (this._handler) {
        this._web = data => this._handler({type:"message",data,target:this});
        this.on("message",this._web);
      }
    }
    get onmessage() { return this._handler ?? null; }
    close(cb) {
      if (cb) this.once("close",cb);
      if (owned.has(this)) {
        host(CLOSE,owned.get(this));
        release(this);
      }
    }
  }
  for (const [alias,name] of [["addListener","on"],["removeListener","off"]])
    Object.defineProperty(MessagePort.prototype,alias,Object.getOwnPropertyDescriptor(MessagePort.prototype,name));
  class MessageChannel {
    constructor() {
      const id = host(PAIR);
      this.port1 = new MessagePort(key,id);
      this.port2 = new MessagePort(key,id+1);
    }
  }

  class Worker extends EventEmitter {
    constructor(filename, options={}) {
      super();
      if (options.argv !== undefined && !Array.isArray(options.argv))
        throw Object.assign(new TypeError("Worker argv must be an array"), {code:"ERR_INVALID_ARG_TYPE"});
      if (options.eval || options.env === api.SHARE_ENV)
        throw Object.assign(new Error("Worker eval and shared environments are unavailable"), {code:"ERR_NOT_SUPPORTED"});
      const path = modules["node:path"];
      const internal = filename === key;
      if (!internal) {
        if (filename instanceof URL) filename = modules["node:url"].fileURLToPath(filename);
        if (typeof filename !== "string")
          throw Object.assign(new TypeError("Worker filename must be a string or URL"), {code:"ERR_INVALID_ARG_TYPE"});
        if (!path.isAbsolute(filename) && !/^\.\.?[/\\]/.test(filename))
          throw Object.assign(new TypeError("Worker path must be absolute or relative to the current directory"), {code:"ERR_WORKER_PATH"});
      }
      const execArgv = handle._ctx.workerExecArgv(options.execArgv);
      const {port1,port2} = new MessageChannel();
      this._port = port1;
      this.threadName = options.name ?? "WorkerThread";
      const initial = {parentPort:port2,workerData:options.workerData,environment,execArgv,internal,
        env:{...(options.env ?? proc.env)},argv:(options.argv ?? []).map(String),name:this.threadName};
      try {
        this.threadId = send(SPAWN,internal ? "" : path.resolve(filename),initial,[port2,...(options.transferList ?? [])]);
      } catch (error) {
        port1.close(); port2.close(); throw error;
      }
      workers.set(this.threadId,this);
      port1.on("message",value => this.emit("message",value));
      port1.on("messageerror",err => this.emit("messageerror",err));
      port1.unref();
    }
    postMessage(value, transfer) { this._port.postMessage(value,transfer); }
    ref() { host(KEEP,this.threadId,true); }
    unref() { host(KEEP,this.threadId,false); }
    terminate() {
      if (this.threadId === -1) return Promise.resolve(undefined);
      this.ref();
      const done = new Promise(resolve => this.once("exit",resolve));
      host(STOP,this.threadId);
      return done;
    }
    _exit(code,error) {
      workers.delete(this.threadId);
      this.threadId = -1;
      this._port.close();
      if (error !== undefined) {
        const split = /^([A-Za-z]*Error): (.*)/.exec(error);
        const err = new Error(split ? split[2] : error);
        if (split) err.name = split[1];
        this.emit("error",err);
      }
      this.emit("exit",code);
    }
  }

  handle.onWorkerEvent = (kind,id,code,error) => {
    if (kind === 0) lookup(id)?._deliver();
    else if (kind === 1) workers.get(id)?.emit("online");
    else workers.get(id)?._exit(code,error);
  };
  // @ref LLP 0019.003#6-source-loader — the loader has its own realm and loop.
  handle._ctx.loaderWorker = () => new Worker(key,{execArgv:[], name:"Internal Loader Worker"});
  handle._ctx.waitForRegistration = port => decode(host(WAIT,owned.get(port)));
  Object.assign(api,{Worker,MessagePort,MessageChannel,receiveMessageOnPort,
    markAsUncloneable(x) { if (object(x)) uncloneable.add(x); },
    markAsUntransferable(x) { if (object(x)) untransferable.add(x); },
    isMarkedAsUntransferable(x) { return object(x) && untransferable.has(x); },
    setEnvironmentData(k,v) { if (v === undefined) environment.delete(k); else environment.set(k,v); },
    getEnvironmentData(k) { return environment.get(k); },
  });
  for (const ctor of [MessageChannel, MessagePort])
    Object.defineProperty(globalThis,ctor.name,{value:ctor,writable:true,configurable:true});
  const threadId = host(THREAD);
  if (threadId) {
    const initial = decode(host(INITIAL));
    environment = initial.environment;
    Object.assign(api,{threadId,isMainThread:false,parentPort:initial.parentPort,
      workerData:initial.workerData,threadName:initial.name});
    if (initial.internal) {
      handle._ctx.loaderPort = initial.parentPort;
      Object.assign(api,{isInternalThread:true,parentPort:null,workerData:null});
    }
    for (const k of Object.keys(proc.env)) delete proc.env[k];
    Object.assign(proc.env,initial.env);
    proc.execArgv = initial.execArgv;
    proc.argv.push(...initial.argv);
    host(ARGV,initial.argv);
    proc.chdir = () => {throw Object.assign(new Error("process.chdir() is not supported in workers"),
      {code:"ERR_WORKER_UNSUPPORTED_OPERATION"});};
  }
}
