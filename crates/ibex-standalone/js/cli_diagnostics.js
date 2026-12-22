// @ref LLP 0019.003#4-scheduling — queue the warning or throw on the
// next tick. Filtering output belongs to the default event listener.
function installWarnings(ctx) {
  const {proc,modules} = ctx;
  const disabled = new Set();
  let redirect, hinted = false;
  function onWarning(warning) {
    if (!(warning instanceof Error)) return;
    const {name,code,detail} = warning;
    const deprecated = name === "DeprecationWarning";
    if ((deprecated && proc.noDeprecation) || disabled.has(name) || disabled.has(code)) return;
    const trace = proc.traceProcessWarnings || (deprecated && proc.traceDeprecation);
    let message;
    try {
      if (trace) message = warning.stack;
      if (typeof message !== "string") message = String(warning);
    } catch {
      message = Error.prototype.toString.call(warning);
    }
    let text = "(node:" + proc.pid + ") " + (code ? "[" + code + "] " : "") + message;
    if (typeof detail === "string" && detail) text += "\n" + detail;
    if (!trace && !hinted) {
      hinted = true;
      const flag = deprecated ? "--trace-deprecation" : "--trace-warnings";
      text += "\n(Use `node " + flag + " ...` to show where the warning was created)";
    }
    if (redirect) {
      try { modules["node:fs"].appendFileSync(redirect,text + "\n"); return; }
      catch { redirect = undefined; }
    }
    proc.stderr.write(text + "\n");
  }
  ctx.resetWarnings = () => {
    disabled.clear();
    const ambient = !ctx.getOsInfo().restricted;
    redirect = ambient && ctx.standalone ? proc.env.NODE_REDIRECT_WARNINGS : undefined;
    ctx.pendingDeprecation = ambient && proc.env.NODE_PENDING_DEPRECATION === "1";
  };
  ctx.configureWarnings = () => {
    proc.off("warning",onWarning);
    if (!proc.noProcessWarnings && (ctx.getOsInfo().restricted || proc.env.NODE_NO_WARNINGS !== "1")) proc.on("warning",onWarning);
  };
  // @ref LLP 0019.003#6-source-loader — validate environment and explicit
  // options separately, then apply them in effective startup order.
  ctx.warningOption = (flags,i,apply) => {
    const flag = flags[i];
    const enabled = !flag.startsWith("--no-");
    let field, value = enabled;
    switch (enabled ? flag : "--" + flag.slice(5)) {
      case "--warnings": field = "noProcessWarnings"; value = !enabled; break;
      case "--deprecation": field = "noDeprecation"; value = !enabled; break;
      case "--trace-warnings": field = "traceProcessWarnings"; break;
      case "--trace-deprecation": field = "traceDeprecation"; break;
      case "--throw-deprecation": field = "throwDeprecation"; break;
      case "--pending-deprecation":
        if (apply) ctx.pendingDeprecation = enabled;
        return i;
      default: {
        const eq = flag.indexOf("=");
        const name = eq < 0 ? flag : flag.slice(0,eq);
        if (name !== "--disable-warning" && name !== "--redirect-warnings" && name !== "--trace-require-module")
          return -1;
        const arg = eq < 0 ? flags[++i] : flag.slice(eq+1);
        if (!arg || (eq < 0 && arg.startsWith("-")))
          throw Object.assign(new Error(flag + " requires an argument"),{code:"ERR_WORKER_INVALID_EXEC_ARGV"});
        if (name === "--trace-require-module") {
          if (arg !== "all" && arg !== "no-node-modules")
            throw Object.assign(new Error("invalid value for " + name),{code:"ERR_WORKER_INVALID_EXEC_ARGV"});
          if (apply) ctx.traceRequireModule = arg;
        } else if (apply) {
          if (name === "--disable-warning") disabled.add(arg);
          else redirect = arg;
        }
        return i;
      }
    }
    if (apply) {
      if (value) proc[field] = true;
      else delete proc[field];
    }
    return i;
  };
  ctx.resetWarnings();
  ctx.configureWarnings();
  proc.emitWarning = function emitWarning(warning,type,code,ctor) {
    let detail;
    if (type && typeof type === "object" && !Array.isArray(type)) {
      const options = type;
      type = options.type ?? "Warning";
      code = options.code;
      ctor = options.ctor;
      detail = options.detail;
    } else if (typeof type === "function") {
      ctor = type;
      type = code = undefined;
    }
    if (typeof code === "function") {
      ctor = code;
      code = undefined;
    }
    if (type !== undefined && typeof type !== "string") throw ctx.argumentTypeError("type","string",type);
    if (code !== undefined && typeof code !== "string") throw ctx.argumentTypeError("code","string",code);
    if (typeof warning === "string") {
      warning = new Error(warning);
      warning.name = type || "Warning";
      if (code !== undefined) warning.code = code;
      if (typeof detail === "string") warning.detail = detail;
      Error.captureStackTrace?.(warning,typeof ctor === "function" ? ctor : emitWarning);
    } else if (!(warning instanceof Error)) {
      throw ctx.argumentTypeError("warning","string or an instance of Error",warning);
    }
    if (warning.name === "DeprecationWarning") {
      if (proc.noDeprecation) return;
      if (proc.throwDeprecation) {
        proc.nextTick(() => { throw warning; });
        return;
      }
    }
    proc.nextTick(() => proc.emit("warning",warning));
  };
}

// @ref LLP 0019.003#42-diagnostics-channels — keep subscriptions in the VM
// that owns the publisher. An inactive channel can disappear after collection.
export function init(host, handle) {
  const {modules,proc} = handle._ctx;
  installWarnings(handle._ctx);
  if (host.osQuery) {
    const {Date} = globalThis;
    let report;
    // @ref LLP 0019.003#6-source-loader — validate each source of options
    // separately. Apply them only to the VM being launched.
    handle._ctx.reportOption = (flags,i,apply) => {
      const flag = flags[i];
      const enabled = !flag.startsWith("--no-");
      let field, value = enabled;
      switch (enabled ? flag : "--"+flag.slice(5)) {
        case "--report-compact": field = "compact"; break;
        case "--report-exclude-env": field = "excludeEnv"; break;
        case "--report-exclude-network": field = "excludeNetwork"; break;
        case "--report-uncaught-exception": field = "reportOnUncaughtException"; break;
        default: {
          const eq = flag.indexOf("=");
          const name = eq < 0 ? flag : flag.slice(0,eq);
          if (name === "--report-dir" || name === "--report-directory") field = "directory";
          else if (name === "--report-filename") field = "filename";
          else return -1;
          value = eq < 0 ? flags[++i] : flag.slice(eq+1);
          if (value === undefined)
            throw Object.assign(new Error(name+" requires an argument"),{code:"ERR_WORKER_INVALID_EXEC_ARGV"});
        }
      }
      if (apply) proc.report[field] = value;
      return i;
    };
    Object.defineProperty(proc,"report",{configurable:true,enumerable:true,
      get() { return report ??= processReport(host,handle._ctx,Date); },
    });
  }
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

// @ref LLP 0019.003#3-built-in-identity-and-discovery — resolve live
// process, heap and OS state on demand, including after snapshot restore.
function processReport(host,ctx,Date) {
  const {proc,modules} = ctx;
  const os = modules["node:os"];
  const settings = {directory:"",filename:"",compact:false,excludeNetwork:false,
    signal:"SIGUSR2",reportOnFatalError:false,reportOnSignal:false,
    reportOnUncaughtException:false,excludeEnv:false};
  let sequence = 0;

  function stackOf(err) {
    const synthetic = err === undefined;
    if (synthetic) err = new Error("JavaScript Callstack");
    if (!err || typeof err !== "object" || Array.isArray(err))
      throw ctx.argumentTypeError("err","object",err);
    const trace = err.stack;
    if (typeof trace !== "string") return {message:"No stack.",stack:["Unavailable."],errorProperties:{}};
    const [first,...lines] = trace.split("\n");
    const message = synthetic ? "Error [ERR_SYNTHETIC]: JavaScript Callstack" : first;
    const props = [];
    if (synthetic) props.push(["code","ERR_SYNTHETIC"]);
    else for (const name of Object.keys(err)) {
      if (name === "stack" || name === "message") continue;
      try {
        const value = err[name];
        if (typeof value !== "symbol") props.push([name,String(value)]);
      } catch {}
    }
    return {message, stack:lines.map(s=>s.trim()).filter(Boolean), errorProperties:Object.fromEntries(props)};
  }

  function heap() {
    const stats = host.heapStats(), heapSpaces = {};
    let totalMemory = 0, totalCommittedMemory = 0;
    for (const region of modules["node:v8"].getHeapSpaceStatistics()) {
      const {space_name,space_size,space_used_size,space_available_size,physical_space_size} = region;
      totalMemory += space_size;
      totalCommittedMemory += physical_space_size;
      heapSpaces[space_name] = {memorySize:space_size,committedMemory:physical_space_size,
        capacity:space_used_size+space_available_size,used:space_used_size,available:space_available_size};
    }
    return {totalMemory,executableMemory:0,totalCommittedMemory,availableMemory:stats.total_available_size,
      usedMemory:stats.used_heap_size,memoryLimit:stats.heap_size_limit,externalMemory:stats.external_memory,heapSpaces};
  }

  function cpu(user,system) {
    const elapsed = Math.max(1,proc.uptime()) * 10000;
    return {userCpuSeconds:user/1e6,kernelCpuSeconds:system/1e6,cpuConsumptionPercent:(user+system)/elapsed,
      userCpuConsumptionPercent:user/elapsed,kernelCpuConsumptionPercent:system/elapsed};
  }

  function resources() {
    const r = proc.resourceUsage();
    return {free_memory:os.freemem(),total_memory:os.totalmem(),rss:host.rss(),available_memory:proc.availableMemory(),
      ...cpu(r.userCPUTime,r.systemCPUTime),maxRss:r.maxRSS*1024,
      pageFaults:{IORequired:r.majorPageFault,IONotRequired:r.minorPageFault},
      fsActivity:{reads:r.fsRead,writes:r.fsWrite}};
  }

  function endpoint(ip,port) {
    if (!ip) return null;
    return ip.includes(":") ? {ip6:ip,host:ip,port} : {ip4:ip,host:ip,port};
  }

  // The public libuv array describes Ibex handles. Never invent libuv
  // pointers, descriptors or DNS names for the underlying transports.
  function handles() {
    const result = [];
    ctx.visitResources((kind,refed,target)=>{
      const h = {is_active:true,is_referenced:!!refed};
      switch (kind) {
        case "TCPServerWrap":
          h.type = "tcp";
          h.localEndpoint = endpoint(target._address?.address ?? target.hostname,target._address?.port ?? target.port);
          h.remoteEndpoint = null;
          h.readable = h.writable = false;
          h.writeQueueSize = 0;
          break;
        case "TCPSocketWrap":
          h.type = "tcp";
          h.localEndpoint = endpoint(target.localAddress,target.localPort);
          h.remoteEndpoint = endpoint(target.remoteAddress,target.remotePort);
          h.readable = !!target.readable;
          h.writable = !!target.writable;
          h.writeQueueSize = target.writableLength || 0;
          break;
        case "UDPWrap": {
          h.type = "udp";
          const local = target._address("address");
          const peer = target._connected && target._address("remoteAddress");
          h.localEndpoint = endpoint(local.address,local.port);
          h.remoteEndpoint = peer ? endpoint(peer.address,peer.port) : null;
          break;
        }
        case "ProcessWrap": h.type = "process"; h.pid = target.pid; break;
        case "Timeout": h.type = "timer"; h.repeat = target._repeat || 0; break;
        case "Immediate": h.type = "check"; break;
        case "MessagePort": h.type = "async"; break;
        case "PipeWrap": h.type = "pipe"; break;
        default: return;
      }
      result.push(h);
    });
    return result;
  }

  function snapshot(err,filename,trigger,event) {
    const javascriptStack = stackOf(err);
    const now = new Date();
    const header = {reportVersion:5,event,trigger,filename,dumpEventTime:now.toISOString().slice(0,19)+"Z",
      dumpEventTimeStamp:String(now.getTime()),processId:proc.pid,threadId:modules["node:worker_threads"].threadId,
      cwd:proc.cwd(),commandLine:[proc.argv0,...proc.execArgv,...proc.argv.slice(1)],nodejsVersion:proc.version,
      wordSize:proc.arch==="ia32" || proc.arch==="arm" ? 32 : 64,arch:proc.arch,platform:proc.platform,
      componentVersions:{...proc.versions},release:{...proc.release},
      osName:os.type(),osRelease:os.release(),osVersion:os.version(),osMachine:os.machine(),
      cpus:os.cpus().map(({model,speed,times})=>({model,speed,...times})),host:os.hostname()};
    const glibc = host.osQuery("glibcVersionRuntime");
    if (glibc) header.glibcVersionRuntime = glibc;
    if (!settings.excludeNetwork) {
      header.networkInterfaces = [];
      for (const [name,rows] of Object.entries(os.networkInterfaces()))
        for (const {internal,mac,address,netmask,family,scopeid} of rows) {
          const item = {name,internal,mac,address,netmask,family};
          if (scopeid !== undefined) item.scopeid = scopeid;
          header.networkInterfaces.push(item);
        }
    }
    const thread = proc.threadCpuUsage();
    const report = {header,javascriptStack,javascriptHeap:heap(),nativeStack:[],resourceUsage:resources(),
      uvthreadResourceUsage:cpu(thread.user,thread.system),libuv:handles(),workers:[]};
    if (!settings.excludeEnv) report.environmentVariables = Object.fromEntries(Object.entries(proc.env));
    const limits = host.osQuery("userLimits");
    report.userLimits = {};
    for (let i=0;i<limits.length;i+=3)
      report.userLimits[limits[i]] = {soft:limits[i+1],hard:limits[i+2]};
    report.sharedObjects = host.osQuery("sharedObjects");
    return report;
  }

  function getReport(err) { return snapshot(err,null,"GetReport","JavaScript API"); }

  function save(file,err,trigger,event) {
    if (!file) {
      const date = new Date().toISOString().slice(0,19).replaceAll("-","").replaceAll(":","").replace("T",".");
      const thread = modules["node:worker_threads"].threadId;
      file = "report."+date+"."+proc.pid+"."+thread+"."+String(++sequence).padStart(3,"0")+".json";
    }
    const data = snapshot(err,file,trigger,event);
    const contents = JSON.stringify(data,null,settings.compact ? 0 : 2)+"\n";
    if (file==="stdout" || file==="stderr") {
      proc[file].write(contents);
      return file;
    }
    const path = settings.directory ? modules["node:path"].join(settings.directory,file) : file;
    try {
      modules["node:fs"].writeFileSync(path,contents,{mode:0o600});
    } catch (e) {
      proc.stderr.write("\nFailed to open Node.js report file: "+file+" (errno: "+Math.abs(e.errno)+")\n");
      return "";
    }
    proc.stderr.write("\nWriting Node.js report to file: "+file+"\nNode.js report completed\n");
    return file;
  }
  function writeReport(file,err) {
    if (file && typeof file === "object") { err = file; file = undefined; }
    if (file !== undefined && typeof file !== "string") throw ctx.argumentTypeError("file","string",file);
    return save(file || settings.filename,err,"API","JavaScript API");
  }
  const api = {writeReport,getReport};
  for (const key of Object.keys(settings)) {
    Object.defineProperty(api,key,{enumerable:true,configurable:true,
      get() { return settings[key]; },
      set(value) {
        const type = typeof settings[key];
        if (typeof value !== type) throw ctx.argumentTypeError(key.startsWith("reportOn") ? "trigger" : key,type,value);
        if (key === "signal" && !Object.hasOwn(os.constants.signals,value))
          throw Object.assign(new TypeError("Unknown signal: "+value),{code:"ERR_UNKNOWN_SIGNAL"});
        if (value && (key === "reportOnFatalError" || key === "reportOnSignal"))
          throw Object.assign(new Error("Unsupported report trigger: "+key),{code:"ERR_NOT_IMPLEMENTED"});
        if (key === "reportOnUncaughtException") {
          ctx.reportException = value ? err => {
            try { save(settings.filename,err,"Exception","Exception"); } catch {}
          } : undefined;
        }
        settings[key] = value;
      },
    });
  }
  return api;
}
