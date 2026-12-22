// @ref LLP 0019.003#45-worker-threads — only the native source host installs this module.
export function init(host, handle) {
  const {modules, proc, EventEmitter, portBridge} = handle._ctx;
  const {send, decode, errors, owned, MessageChannel, receiveMessageOnPort} = portBridge;
  delete handle._ctx.portBridge;
  const {URL} = globalThis;
  const api = modules["node:worker_threads"];
  const THREAD = 0;
  const SPAWN = 7, INITIAL = 8, KEEP = 9, STOP = 10, ARGV = 11, WAIT = 12, RULES = 13;
  const ENV_INIT = 14, ENV_GET = 15, ENV_SET = 16, ENV_KEYS = 17;
  handle._ctx.sharedRules = (key, offset, add) => host(RULES, offset, key, add);
  const workers = new Map(), key = Symbol("Worker");
  const spawn = host.bind(undefined,SPAWN);
  let environment = new Map();

  // @ref LLP 0019.003#45-worker-threads — a fatal exception carries
  // diagnostics that structuredClone intentionally omits. Keep the
  // descriptor protocol confined to the worker's private channel.
  function describeError(error) {
    const seen = new Set(), chain = [];
    while (error instanceof Error && !seen.has(error)) {
      seen.add(error);
      let type, cause;
      const levels = new Set(), descriptors = new Map(), fields = new Map();
      for (let p = error; p && p !== Object.prototype && !levels.has(p); p = Object.getPrototypeOf(p)) {
        levels.add(p);
      }
      // Preserve inherited key order but evaluate only the final getter.
      for (const p of [...levels].reverse()) {
        const builtin = Object.keys(errors).find(name => p === errors[name].prototype);
        if (builtin) type = builtin;
        for (const key of Object.getOwnPropertyNames(p)) {
          if (key === "constructor" || (key === "stack" && p === Error.prototype)) continue;
          const desc = Object.getOwnPropertyDescriptor(p,key);
          if (!desc) continue;
          // Node's inherited data fields do not carry VM lockdown flags.
          if (builtin && (key === "name" || key === "message")) desc.writable = desc.configurable = true;
          descriptors.set(key,desc);
        }
      }
      for (const [key,desc] of descriptors) {
        let value;
        // A throwing formatter or getter must not hide the original error.
        try { value = "value" in desc ? desc.value : error[key]; }
        catch { continue; }
        if (typeof value === "function" || typeof value === "symbol") continue;
        if (key === "cause" && value instanceof Error) {
          cause = value;
          value = undefined;
        }
        fields.set(key,{value,enumerable:desc.enumerable,configurable:desc.configurable,
          writable:!!desc.writable});
      }
      chain.push([type || "Error",fields]);
      error = cause;
    }
    return chain;
  }

  function restoreError(chain) {
    let cause;
    for (let i = chain.length - 1; i >= 0; i--) {
      const [type,fields] = chain[i];
      const value = Object.create(errors[type].prototype);
      for (const [key,desc] of fields) {
        if (key === "cause" && cause) desc.value = cause;
        Object.defineProperty(value,key,desc);
      }
      // The VM has an inherited empty stack string. Node reports no
      // trace if a stack getter failed, and never captures a parent frame.
      if (!fields.has("stack")) Object.defineProperty(value,"stack",{value:undefined,configurable:true});
      cause = value;
    }
    return cause;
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
      if (message[0] === -1) {
        const [,data,kind,code] = message;
        const value = kind === "error" ? restoreError(data) : kind === "symbol" ? Symbol.for(data) : data;
        owner._failure = {value,code};
        return;
      }
      const [fd,data,full] = message;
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
        try {
          if (err instanceof Error) {
            port.postMessage([-1,describeError(err),"error",code]);
            return;
          }
        } catch { /* A custom property may contain an uncloneable value. */ }
        try { port.postMessage([-1,key ?? err,key === undefined ? "value" : "symbol",code]); }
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
    // Moving the keys into shared storage leaves the active time zone intact.
    envHandler.clearLocal();
    const read = k => typeof k === "string" ? host(ENV_GET,k) : undefined;
    Object.assign(envHandler,{
      write(k,v) { if (v === undefined) host(ENV_SET,k); else host(ENV_SET,k,v); },
      get(target,k,receiver) { return read(k) ?? Reflect.get(target,k,receiver); },
      has(target,k) { return read(k) !== undefined || k in target; },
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
        env,defaults,exposeGC:handle._ctx.exposeGC,argv,name:this.threadName,loaderFlags:internal ? handle._ctx.loaderFlags : undefined};
      // Subscribe before the new thread can queue a message followed by exit.
      port1.on("message",value => this.emit("message",value));
      port1.on("messageerror",err => this.emit("messageerror",err));
      port1.unref();
      try {
        const transfer = io ? [port2,io.port2] : [port2];
        this.threadId = send(internal || entry ? "" : path.resolve(filename),initial,
          transfer.concat([...(options.transferList ?? [])]),spawn);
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
      this._finishIO = undefined;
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
      // Termination promises listen for exit. Drop user closures only
      // after delivering that last event, including on a listener throw.
      try { this.emit("exit",code); }
      finally {
        this._failure = undefined;
        this.removeAllListeners();
      }
    }
  }

  if (Symbol.asyncDispose) Worker.prototype[Symbol.asyncDispose] = async function() { await this.terminate(); };
  handle.onWorkerEvent = handle._ctx.turn((kind,id,code,error) => {
    if (kind === 1) workers.get(id)?.emit("online");
    else workers.get(id)?._exit(code,error);
  });
  // @ref LLP 0019.003#6-source-loader — the loader has its own realm and loop.
  handle._ctx.loaderWorker = () => new Worker(key,{name:"Internal Loader Worker"});
  handle._ctx.waitForRegistration = port => decode(host(WAIT,owned.get(port)));
  Object.assign(api,{Worker,
    setEnvironmentData(k,v) { if (v === undefined) environment.delete(k); else environment.set(k,v); },
    getEnvironmentData(k) { return environment.get(k); },
  });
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
    if (handle._ctx.getOsInfo().restricted && localEnv.NODE_TEST_CONTEXT === "child-v8") {
      handle._ctx.testPort = initial.parentPort;
    }
    handle._ctx.envDefaults = initial.defaults;
    handle._ctx.exposeGC = initial.exposeGC;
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
