// @ref LLP 0019.003#45-worker-threads — only the native source host installs this module.
export function init(host, handle) {
  const {modules, proc, EventEmitter, captureCallback} = handle._ctx;
  const {MessageEvent, URL} = globalThis;
  const api = modules["node:worker_threads"];
  const THREAD = 0, PAIR = 1, POST = 2, RECEIVE = 3, REF = 4, LISTEN = 5, CLOSE = 6;
  const SPAWN = 7, INITIAL = 8, KEEP = 9, STOP = 10, ARGV = 11, WAIT = 12, RULES = 13;
  const ENV_INIT = 14, ENV_GET = 15, ENV_SET = 16, ENV_KEYS = 17;
  handle._ctx.sharedRules = (key, offset, add) => host(RULES, offset, key, add);
  const ports = new Map(), workers = new Map();
  const owned = new WeakMap(), key = Symbol("MessagePort");
  let environment = new Map();
  function object(value) { return value !== null && (typeof value === "object" || typeof value === "function"); }

  function send(op, target, value, transfer) {
    const {fields, ids, buffers, movedPorts, links, files, fileMoves} = pack(value,transfer,false,target,op === POST);
    let result;
    try { result = host(op, target, fields, ids, buffers, fileMoves, op === SPAWN && value.env === null); }
    catch (err) {
      for (const finish of links) finish(false);
      throw err;
    }
    for (const file of files.keys()) handle._ctx.fileHandles.detach(file,false);
    for (const port of movedPorts) release(port);
    for (const finish of links) finish(true);
    if (op === POST && result === false)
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
      send(POST,owned.get(this),value,transferList(transfer));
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

  // @ref LLP 0019.003#45-worker-threads — keep stdio off the user's port.
  // Small writes (including exit handlers) leave the isolate synchronously.
  // At a full window, wait for the reader before accepting the next write.
  function stdio(port, owner, child, stdin) {
    const {Readable, Writable, Buffer} = handle._ctx;
    const readers = [], waiting = [], blocked = [];
    let reading = false, closed = false;
    function update() {
      if (child && (reading || waiting[1] || waiting[2])) port.ref();
      else port.unref();
    }
    function acknowledge(fd) {
      if (blocked[fd]) {
        blocked[fd] = false;
        port.postMessage([fd]);
      }
    }
    function reader(fd) {
      const stream = new Readable({
        read() {
          if (child && !reading) { reading = true; update(); }
          acknowledge(fd);
        },
        destroy(err, done) {
          if (child) { reading = false; update(); }
          acknowledge(fd);
          done(err);
        },
      });
      readers[fd] = stream;
      return stream;
    }
    function writer(fd) {
      let bytes = 0;
      return new Writable({
        write(chunk, enc, done) {
          if (closed) return done();
          bytes += chunk.length;
          const full = bytes >= this.writableHighWaterMark;
          // Copy just the range written, even when backed by a pooled slab.
          const data = chunk.byteLength === chunk.buffer.byteLength && !(chunk.buffer instanceof SharedArrayBuffer)
            ? chunk : new Uint8Array(chunk);
          port.postMessage([fd,data,full]);
          if (!full) return done();
          bytes = 0;
          waiting[fd] = done;
          update();
        },
        final(done) {
          if (!closed) port.postMessage([fd,null]);
          done();
        },
      });
    }
    function resume(fd) {
      const done = waiting[fd];
      waiting[fd] = undefined;
      update();
      done?.();
    }
    function deliver(message) {
      const [fd,data,full,code] = message;
      if (fd === -1) {
        owner._failure = {value:full ? Symbol.for(data) : data,code};
        return;
      }
      if (message.length === 1) return resume(fd);
      const stream = readers[fd];
      if (data === null) {
        if (child) { reading = false; update(); }
        stream.push(null);
      } else {
        const ready = stream.push(Buffer.from(data.buffer,data.byteOffset,data.byteLength));
        if (full) {
          blocked[fd] = true;
          if (ready || stream.destroyed) acknowledge(fd);
        }
      }
    }
    port.on("message",deliver);
    port.unref();
    if (child) {
      owner.stdin = reader(0);
      if (!stdin) owner.stdin.push(null);
      owner.stdout = writer(1);
      owner.stderr = writer(2);
      handle._ctx.workerFailure = (err,code) => {
        const key = typeof err === "symbol" ? Symbol.keyFor(err) : undefined;
        try { port.postMessage([-1,key === undefined ? err : key,key !== undefined,code]); }
        catch { /* Fall back to the host's exception summary. */ }
      };
      return;
    }
    owner.stdin = stdin ? writer(0) : null;
    owner.stdout = reader(1);
    owner.stderr = reader(2);
    return () => {
      // A fast child can finish before the listener has even been installed.
      let packet;
      while ((packet = receiveMessageOnPort(port))) deliver(packet.message);
      closed = true;
      port.close();
      resume(0);
      owner.stdout.push(null);
      owner.stderr.push(null);
    };
  }

  // @ref LLP 0019.003#45-worker-threads — a saved reference to the
  // original environment stays live. Installing the extra traps lazily
  // keeps ordinary (unshared) reads local to their VM.
  const localEnv = proc.env, {envHandler} = handle._ctx;
  function shareEnvironment(inherit) {
    if (envHandler.write) return;
    const keys = Object.keys(localEnv);
    if (!inherit) {
      const pairs = [];
      for (const k of keys) pairs.push(k,localEnv[k]);
      host(ENV_INIT,pairs);
    }
    // The target remains extensible and has no stale own properties.
    for (const k of keys) delete localEnv[k];
    const read = k => typeof k === "string" ? host(ENV_GET,k) : undefined;
    Object.assign(envHandler,{
      write(k,v) { host(ENV_SET,k,v); },
      get(target,k,receiver) { return read(k) ?? Reflect.get(target,k,receiver); },
      has(target,k) { return read(k) !== undefined || k in target; },
      deleteProperty(target,k) {
        if (typeof k === "string") host(ENV_SET,k);
        return true;
      },
      ownKeys() { return host(ENV_KEYS); },
      getOwnPropertyDescriptor(target,k) {
        const value = read(k);
        if (value !== undefined) return {value,configurable:true,writable:true,enumerable:true};
      },
    });
  }

  class Worker extends EventEmitter {
    constructor(filename, options={}) {
      super();
      if (options.argv !== undefined && !Array.isArray(options.argv))
        throw Object.assign(new TypeError("Worker argv must be an array"), {code:"ERR_INVALID_ARG_TYPE"});
      const requested = options.env;
      const share = requested === api.SHARE_ENV;
      if (!share && requested != null && typeof requested !== "object")
        throw handle._ctx.argumentTypeError("options.env","object or one of undefined, null, or worker_threads.SHARE_ENV",requested);
      const path = modules["node:path"];
      const internal = filename === key;
      let entry;
      if (options.eval) {
        if (typeof filename !== "string")
          throw Object.assign(new TypeError("The property 'options.eval' must be false when 'filename' is not a string. Received " +
            modules["node:util"].inspect(options.eval)), {code:"ERR_INVALID_ARG_VALUE"});
        entry = {source:filename};
      } else if (filename instanceof URL && filename.protocol === "data:") {
        entry = {url:filename.href};
      } else if (!internal) {
        if (filename instanceof URL) filename = modules["node:url"].fileURLToPath(filename);
        if (typeof filename !== "string")
          throw handle._ctx.argumentTypeError("filename","string or an instance of URL",filename);
        if (!path.isAbsolute(filename) && !/^\.\.?[/\\]/.test(filename)) {
          const url = /^(file:\/\/|data:)/.exec(filename);
          const hint = url ? " Wrap " + url[0] + " URLs with `new URL`." : "";
          throw Object.assign(new TypeError("Worker path must be absolute or relative to the current directory." + hint), {code:"ERR_WORKER_PATH"});
        }
      }
      const {execArgv, defaults} = internal
        ? {execArgv:proc.execArgv, defaults:handle._ctx.envDefaults}
        : handle._ctx.workerExecArgv(options.execArgv);
      if (share) shareEnvironment(false);
      const env = share ? null : Object.fromEntries(Object.entries(requested ?? localEnv).map(([k,v]) => [k,String(v)]));
      const argv = (options.argv ?? []).map(String);
      const {port1,port2} = new MessageChannel();
      const io = internal ? null : new MessageChannel();
      this._port = port1;
      this.threadName = options.name ?? "WorkerThread";
      const initial = {parentPort:port2,io:io?.port2,stdin:!!options.stdin,workerData:options.workerData,environment,execArgv,internal,entry,
        env,defaults,argv,name:this.threadName,loaderFlags:internal ? handle._ctx.loaderFlags : undefined};
      // Subscribe before the new thread can queue a message followed by exit.
      port1.on("message",value => this.emit("message",value));
      port1.on("messageerror",err => this.emit("messageerror",err));
      port1.unref();
      try {
        const transfer = io ? [port2,io.port2] : [port2];
        this.threadId = send(SPAWN,internal || entry ? "" : path.resolve(filename),initial,
          transfer.concat([...(options.transferList ?? [])]));
      } catch (error) {
        io?.port1.close(); io?.port2.close();
        port1.close(); port2.close(); throw error;
      }
      workers.set(this.threadId,this);
      if (io) {
        this._finishIO = stdio(io.port1,this,false,options.stdin);
        if (!options.stdout) this.stdout.on("data",chunk => proc.stdout.write(chunk));
        if (!options.stderr) this.stderr.on("data",chunk => proc.stderr.write(chunk));
        proc.nextTick(() => proc.emit("worker",this));
      }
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
      this.threadName = null;
      this._port.close();
      this._finishIO?.();
      // @ref LLP 0019.003#45-worker-threads — exit listeners can change
      // both the error and the final status before the parent sees them.
      if (error !== undefined && this._failure) {
        code = this._failure.code;
        this.emit("error",this._failure.value);
      } else if (error !== undefined) {
        const split = /^([A-Za-z]*Error): ([\s\S]*)/.exec(error);
        const Ctor = split && Object.hasOwn(errors,split[1]) ? errors[split[1]] : Error;
        const err = new Ctor(split ? split[2] : error);
        if (split) err.name = split[1];
        this.emit("error",err);
      }
      this.emit("exit",code);
    }
  }

  if (Symbol.asyncDispose) Worker.prototype[Symbol.asyncDispose] = async function() { await this.terminate(); };
  handle.onWorkerEvent = handle._ctx.turn((kind,id,code,error) => {
    if (kind === 0) lookup(id)?._deliver();
    else if (kind === 1) workers.get(id)?.emit("online");
    else workers.get(id)?._exit(code,error);
  });
  // @ref LLP 0019.003#6-source-loader — the loader has its own realm and loop.
  handle._ctx.loaderWorker = () => new Worker(key,{name:"Internal Loader Worker"});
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
    if (initial.io) stdio(initial.io,proc,true,initial.stdin);
    if (initial.internal) {
      handle._ctx.loaderPort = initial.parentPort;
      handle._ctx.loaderFlags = initial.loaderFlags;
      Object.assign(api,{isInternalThread:true,parentPort:null,workerData:null});
    }
    if (initial.env === null) shareEnvironment(true);
    else {
      for (const k of Object.keys(localEnv)) delete localEnv[k];
      Object.assign(localEnv,initial.env);
    }
    handle._ctx.envDefaults = initial.defaults;
    proc.execArgv = initial.execArgv;
    if (initial.entry) {
      handle._ctx.workerEntry = initial.entry;
      if (initial.entry.source !== undefined) initial.argv.unshift("[worker eval]");
    }
    proc.argv.push(...initial.argv);
    host(ARGV,initial.argv);
    proc.chdir = () => {throw Object.assign(new Error("process.chdir() is not supported in workers"),
      {code:"ERR_WORKER_UNSUPPORTED_OPERATION"});};
  }
}
