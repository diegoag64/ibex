// @ref LLP 0019.003#44-child-processes — one launch path for direct and shell commands.
export function init(host, handle, validators) {
  const {URL} = globalThis;
  const {Buffer, EventEmitter, Readable, Writable, activeChildren, modules, proc, fileURLToPath} = handle._ctx;
  const {received, invalidType, fsError, checkInt, toPathStr, parseEncodingOpt, abortError} = validators;
  const custom = Symbol.for("nodejs.util.promisify.custom");
  const childStreams = new WeakMap();
  let warnedShellArgs = false;

  function outputLimit(options) {
    const n = options.maxBuffer === undefined ? 1024 * 1024 : options.maxBuffer;
    if (typeof n !== "number" || !(n >= 0))
      throw fsError("ERR_OUT_OF_RANGE", 'The value of "options.maxBuffer" must be a non-negative number', RangeError);
    return n;
  }

  function packEnvPairs(envObj) {
    if (!envObj || typeof envObj !== "object") return null;
    const out = [];
    const names = [];
    for (const k in envObj) names.push(k);
    const windows = proc.platform === "win32";
    if (windows) names.sort();
    for (const k of names) {
      if (windows && out.some((key,i) => !(i % 2) && handle._ctx.envNamesEqual(key,k))) continue;
      const value = envObj[k];
      if (value !== undefined) { out.push(k); out.push(String(value)); }
    }
    return out;
  }

  // @ref LLP 0019.003#3-built-in-identity-and-discovery — argv0 changes the
  // child's invocation name, never which executable is launched.
  function launchOptions(file, args, opts, sync = false) {
    if (typeof file !== "string") throw invalidType("file", "of type string");
    if (!file.length || file.includes("\0")) throw fsError("ERR_INVALID_ARG_VALUE", "Invalid executable name");
    if (!Array.isArray(args) && args && typeof args === "object") opts = args;
    opts ??= {};
    const argv0 = opts.argv0;
    if (argv0 != null && typeof argv0 !== "string") {
      throw Object.assign(new TypeError('The "options.argv0" property must be of type string. Received ' + received(argv0)),
        {code:"ERR_INVALID_ARG_TYPE"});
    }
    if (argv0?.includes("\0")) {
      throw Object.assign(new TypeError("The property 'options.argv0' must be a string without null bytes"),
        {code:"ERR_INVALID_ARG_VALUE"});
    }
    let argv = Array.isArray(args) ? args.map(String) : [];
    if (argv.some(s => s.includes("\0"))) throw fsError("ERR_INVALID_ARG_VALUE", "Arguments must not contain null bytes");
    const shell = opts.shell;
    if (shell != null && typeof shell !== "string" && typeof shell !== "boolean")
      throw invalidType("options.shell", "a boolean or string");
    if (shell) {
      if (argv.length && !warnedShellArgs) {
        warnedShellArgs = true;
        proc.emitWarning("Passing args to a child process with shell option true can lead to security " +
          "vulnerabilities, as the arguments are not escaped, only concatenated.", "DeprecationWarning", "DEP0190");
      }
      const command = [file, ...argv].join(" ");
      const win = proc.platform === "win32";
      file = typeof shell === "string" ? shell : win ? (proc.env.ComSpec || "cmd.exe") : "/bin/sh";
      argv = win && /(?:^|[\\/])cmd(?:\.exe)?$/i.test(file)
        ? ["/d", "/s", "/c", '"' + command + '"'] : ["-c", command];
    }
    const cwd = opts?.cwd == null ? "" : toPathStr(opts.cwd);
    const stdio = opts?.stdio ?? "pipe";
    const slots = typeof stdio === "string" ? [stdio, stdio, stdio] : stdio;
    if (!Array.isArray(slots) || slots.length > 65536)
      throw Object.assign(new TypeError("Unsupported stdio configuration"), {code:"ERR_INVALID_ARG_VALUE"});
    const ipc = slots.indexOf("ipc");
    const mode = opts.serialization;
    if (!sync && mode !== undefined && mode !== "json" && mode !== "advanced")
      throw Object.assign(new TypeError("The property 'options.serialization' must be one of: " +
        "undefined, 'json', 'advanced'. Received " + modules["node:util"].inspect(mode)),
        {code:"ERR_INVALID_ARG_VALUE"});
    if (ipc >= 0) {
      if (!handle._ctx.connectIpc) throw Object.assign(new Error("IPC is unavailable on this host"), {code:"ERR_METHOD_NOT_IMPLEMENTED"});
      if (slots.lastIndexOf("ipc") !== ipc)
        throw Object.assign(new Error("Child process can have only one IPC pipe"), {code:"ERR_IPC_ONE_PIPE"});
    }
    // Keep the common three descriptors in the mask. Explicit remaps
    // and extra pipes need their full slot numbers, independently of IPC.
    let mask = 0;
    const count = Math.max(3, slots.length);
    const routes = [];
    let shared;
    for (let fd = 0; fd < count; fd++) {
      const entry = slots[fd];
      if (host.ipc && modules["node:net"] && entry instanceof modules["node:net"].Socket &&
          entry._id && !entry.encrypted && !entry.destroyed) {
        routes.push(String(fd),"socket:" + entry._id);
        continue;
      }
      // @ref LLP 0019.003#44-child-processes — duplicate a live listener
      // before the parent can close it. Never pass an OS number through JS.
      const server = handle._ctx.netTransfer?.serverHandles.get(entry);
      if (host.ipc && server?.listening && entry === server._handle) {
        routes.push(String(fd), "socket:" + server._id);
        continue;
      }
      const childStream = typeof entry === "object" && childStreams.get(entry);
      if (childStream && host.ipc) {
        if (entry.destroyed) throw fsError("ERR_INVALID_ARG_VALUE", "Cannot redirect a closed pipe");
        if (entry.readable) (shared ??= []).push(entry);
        routes.push(String(fd), childStream.id + ":" + childStream.fd);
        continue;
      }
      const mode = entry?.fd ?? entry;
      if (mode === "ignore" || mode === "ipc" || (mode == null && fd >= 3)) continue;
      if (mode == null || mode === "pipe" || mode === "overlapped" || (typeof mode === "number" && mode < 0)) {
        if (fd < 3) mask |= 1 << fd;
        else if (sync ? host.ipc : host.tcpAdopt) routes.push(String(fd), "pipe");
        else throw fsError("ERR_METHOD_NOT_IMPLEMENTED", "Extra pipes require Unix and async pipes require net");
      } else if (fd < 3 && (mode === "inherit" || mode === fd)) mask |= 8 << fd;
      else if (host.ipc && (mode === "inherit" || (Number.isInteger(mode) && mode <= 0x7fffffff)))
        routes.push(String(fd), String(mode === "inherit" ? fd : mode));
      else throw Object.assign(new TypeError("Unsupported stdio entry at index " + fd), {code:"ERR_INVALID_ARG_VALUE"});
    }
    const envPairs = packEnvPairs(opts.env ?? proc.env);
    return {file, argv0, argv, cwd, mask, envPairs, options:opts, ipc, count, routes, shared, mode};
  }

  // The host stops the outstanding read before duplicating its pipe.
  // Suppress prefetch until the owner explicitly resumes the stream.
  function pauseShared(streams) {
    if (!streams) return;
    for (const stream of streams) {
      stream.pause();
      stream._reading = false;
      childStreams.get(stream).shared = true;
    }
  }

  // @ref LLP 0019.003#44-child-processes — negative wait results encode signals.
  function signalName(code) {
    if (code >= 0) return null;
    const signals = modules["node:os"].constants.signals;
    return Object.keys(signals).find(name => signals[name] === -code) ?? null;
  }
  function spawnError(error, argv) {
    error.syscall += " " + error.path;
    error.message = error.syscall + " " + error.code;
    error.spawnargs = argv;
    for (const key of ["message", "name", "stack"]) {
      if (Object.hasOwn(error, key)) Object.defineProperty(error, key, {enumerable:false});
    }
    return error;
  }
  function pipeBuffer(bytes) {
    return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  }

  function spawnSync(cmd, args = [], options = {}) {
    const {file, argv0, argv, cwd, mask, envPairs, options:opts, ipc, count, routes, shared} =
      launchOptions(cmd, args, options, true);
    if (ipc >= 0) throw Object.assign(new Error("IPC cannot be used with synchronous forks"), {code:"ERR_IPC_SYNC_FORK"});
    const enc = parseEncodingOpt(opts);
    if (opts.input != null && typeof opts.input !== "string" && !ArrayBuffer.isView(opts.input))
      throw invalidType("options.stdio[0]", "a string or an instance of Buffer, TypedArray, or DataView");
    const input = typeof opts.input === "string" ? Buffer.from(opts.input, enc || "utf8")
      : ArrayBuffer.isView(opts.input) ? pipeBuffer(opts.input) : null;
    const timeout = checkInt(opts.timeout ?? 0, "timeout", 0xffffffff);
    const signal = parseSignal(opts.killSignal ?? "SIGTERM");
    const maxBuffer = outputLimit(opts);
    pauseShared(shared);
    const res = host.spawnSync(file, argv, cwd, mask, envPairs, argv0, input, timeout, signal, maxBuffer, routes);
    const error = res.error && spawnError(res.error, argv);
    if (error && !res.pid) return {error, pid:0, status:null, signal:null,
      stdout:undefined, stderr:undefined, output:null};
    function decode(bytes) {
      if (!bytes) return null;
      const buf = pipeBuffer(bytes);
      return enc && enc !== "buffer" ? buf.toString(enc) : buf;
    }
    const output = [null, decode(res.stdout), decode(res.stderr)];
    for (let fd = 3; fd < count; fd++) output.push(decode(res["fd" + fd]));
    const result = {pid:res.pid, status:res.status < 0 ? null : res.status, signal:signalName(res.status),
      stdout:output[1], stderr:output[2], output};
    if (error) result.error = error;
    return result;
  }

  function parseSignal(sig) {
    const signals = modules["node:os"].constants.signals;
    const n = typeof sig === "string" ? signals[sig.toUpperCase()] : sig;
    if (!Number.isInteger(n) || (n !== 0 && !Object.values(signals).includes(n)))
      throw Object.assign(new TypeError("Unknown signal: " + sig), {code:"ERR_UNKNOWN_SIGNAL"});
    return n;
  }
  // @ref LLP 0019.003#42-diagnostics-channels — publish the result of the
  // synchronous launch before the asynchronous spawn or error event.
  let spawnTrace;
  class ChildProcess extends EventEmitter {
    constructor() {
      super();
      this.exitCode = this.signalCode = null;
      this._refed = true;
      this.killed = this.connected = false;
      const dc = modules["node:diagnostics_channel"];
      spawnTrace ??= dc.tracingChannel("child_process.spawn");
      if (dc.hasSubscribers("child_process")) dc.channel("child_process").publish({process:this});
    }
    [Symbol.dispose]() { if (!this.killed) this.kill(); }
    ref() { host.childControl(this._id, 3, 1); this._refed = true; }
    unref() { host.childControl(this._id, 3, 2); this._refed = false; }
    kill(sig = "SIGTERM") {
      const n = parseSignal(sig);
      if (!this.pid || !host.childKill(this._id, n)) return false;
      this.killed = true;
      return true;
    }
  }

  // @ref LLP 0019.003#44-child-processes — each handle has its own reference.
  // The wait result triggers exit. Only the last handle to close triggers close.
  // @ref LLP 0019.003#44-child-processes — Unix stdio is a socket pair.
  // Keep the endpoint in the child pump so another spawn can borrow it
  // without inheriting nonblocking mode or competing with a parent read.
  class Pipe {
    #socket;
    #id;
    #fd;
    constructor(socket, id, fd) {
      this.#socket = socket;
      this.#id = id;
      this.#fd = fd;
    }
    readStart() {
      if (!this.#fd || this.#socket.destroyed) return -1;
      host.childControl(this.#id, this.#fd, 3);
      return 0;
    }
    readStop() {
      this.#socket._reading = false;
      host.childControl(this.#id, this.#fd, 5);
      return 0;
    }
    write(bytes) {
      if (host.childPipeWrite(this.#id, bytes, this.#fd)) return true;
      proc.nextTick(() => this.#socket.destroy(Object.assign(new Error("write EPIPE"), {code:"EPIPE"})));
      return false;
    }
    shutdown() {
      // Close stdin on finish. A duplicated writer might still need it.
      if (this.#fd) host.childControl(this.#id, this.#fd, 4);
      proc.nextTick(() => this.#socket._finished());
      return true;
    }
    setRef(refed) { host.childControl(this.#id, this.#fd, refed ? 1 : 2); }
    ref() { this.#socket.ref(); }
    unref() { this.#socket.unref(); }
    hasRef() { return this.#socket._refed; }
    close(callback) {
      if (callback) this.#socket.once("close", callback);
      this.#socket.destroy();
    }
  }

  function spawn(cmd, args = [], opts = {}) {
    const {file, argv0, argv, cwd, mask, envPairs, options, ipc, count, routes, shared, mode} =
      launchOptions(cmd, args, opts);
    const {timeout, signal, killSignal = "SIGTERM"} = options;
    if (timeout != null) checkInt(timeout, "timeout", 0xffffffff);
    if (signal != null && (typeof signal.addEventListener !== "function" || typeof signal.aborted !== "boolean"))
      throw invalidType("options.signal", "an AbortSignal");
    if (killSignal !== "SIGTERM") parseSignal(killSignal);
    const ch = new ChildProcess();
    ch.spawnfile = file;
    ch.spawnargs = [argv0 ?? file, ...argv];
    if (spawnTrace.start.hasSubscribers) {
      const pairs = [];
      for (let i = 0; i < envPairs.length; i += 2) pairs.push(envPairs[i] + "=" + envPairs[i + 1]);
      const stdio = [0,1,2].map(fd => mask & (1 << fd)
        ? {type:"pipe", readable:fd === 0, writable:fd !== 0}
        : mask & (8 << fd) ? {type:"fd", fd} : {type:"ignore"});
      while (stdio.length < count) stdio.push({type:"ignore"});
      if (ipc >= 0) stdio[ipc] = {type:"pipe", ipc:true};
      for (let i = 0; i < routes.length; i += 2) {
        const source = routes[i+1];
        stdio[routes[i]] = source.includes(":") ? {type:"wrap", wrapType:"pipe"} :
          source === "pipe" ? {type:"pipe", readable:false, writable:true} :
          {type:"fd", fd:Number(source)};
      }
      spawnTrace.start.publish({process:ch, options:{...options, file, args:ch.spawnargs,
        cwd:cwd || undefined, envPairs:pairs, stdio}});
    }
    pauseShared(shared);
    const result = host.spawnAsync(file, argv, cwd, mask, envPairs, argv0,
      ipc < 0 ? undefined : ipc, routes, mode === "advanced");
    const {id, pid, error} = result;
    if (error) {
      if (spawnTrace.error.hasSubscribers) spawnTrace.error.publish({process:ch, error});
    } else if (spawnTrace.end.hasSubscribers) spawnTrace.end.publish({process:ch});
    ch._id = id;
    ch.pid = pid;
    const Socket = host.tcpAdopt && modules["node:net"]?.Socket;
    let remaining = 1, pending;
    const bind = handle._ctx.bindContext || (fn => fn);
    function closed(fd) {
      if (id != null && fd !== undefined) host.childControl(id, fd, 0);
      if (--remaining === 0) {
        activeChildren.delete(id);
        ch.emit("close", ch.exitCode, ch.signalCode);
      }
    }
    function pipe(fd) {
      if (!(mask & (1 << fd))) return null;
      remaining++;
      const state = {id, fd};
      if (Socket) {
        const socket = new Socket();
        socket._handle = new Pipe(socket, id, fd);
        if (!fd) {
          socket.readable = false;
          socket.readableEnded = socket._ended = socket._eof = true;
        }
        childStreams.set(socket, state);
        socket.once("close", () => closed(fd));
        return socket;
      }
      const stream = fd ? new Readable({
        read() {
          if (state.shared && this.isPaused()) { this._reading = false; return; }
          state.shared = false;
          host.childControl(id, fd, 3);
        },
      }) : new Writable({
        write(bytes, enc, done) {
          if (host.childPipeWrite(id, bytes, fd)) pending = bind(done);
          else proc.nextTick(done, Object.assign(new Error("write EPIPE"), {code:"EPIPE"}));
        },
      });
      childStreams.set(stream, state);
      if (fd) stream.writable = false;
      else {
        stream.readable = false;
        // Interrupt even a pending write. Writable delays its close callback
        // until that write completes, so waiting for close here can deadlock.
        const destroy = stream.destroy;
        stream.destroy = function(err) {
          if (!this.destroyed && id != null) host.childControl(id, fd, 0);
          return destroy.call(this, err);
        };
      }
      stream.ref = function() { host.childControl(id, fd, 1); return this; };
      stream.unref = function() { host.childControl(id, fd, 2); return this; };
      stream.once("close", () => closed(fd));
      return stream;
    }
    ch.stdin = pipe(0);
    ch.stdout = pipe(1);
    ch.stderr = pipe(2);
    ch.stdio = [ch.stdin, ch.stdout, ch.stderr];
    for (let fd = 3; fd < count; fd++) {
      const socketId = result["fd" + fd];
      const stream = socketId ? handle._ctx.childPipe(socketId) : null;
      if (stream) {
        remaining++;
        stream.once("close", () => closed());
      }
      ch.stdio.push(stream);
    }
    if (error) {
      proc.nextTick(() => {
        ch.exitCode = error.errno;
        for (const stream of ch.stdio) stream?.destroy();
        ch.emit("error", spawnError(error, argv));
        closed(3);
      });
      return ch;
    }
    const deadline = timeout ? setTimeout(() => ch.kill(killSignal), timeout).unref() : null;
    function abort() {
      if (ch.kill(killSignal)) ch.emit("error", abortError(signal));
    }
    if (signal?.aborted) proc.nextTick(abort);
    else if (signal && EventEmitter.addAbortListener && signal instanceof EventTarget) EventEmitter.addAbortListener(signal, abort);
    else signal?.addEventListener("abort", abort, {once:true});
    let onIpc, pendingExit;
    if (ipc >= 0) {
      remaining++;
      onIpc = handle._ctx.connectIpc(ch, id, () => {
        closed();
        if (pendingExit !== undefined) reportExit(pendingExit);
      });
    }
    function reportExit(payload) {
      ch.exitCode = payload < 0 ? null : payload;
      ch.signalCode = signalName(payload);
      ch.stdin?.destroy();
      ch.emit("exit", ch.exitCode, ch.signalCode);
      for (const out of ch.stdio.slice(1)) {
        if (out?.readableFlowing === null && !out.listenerCount("readable")) out.resume();
      }
      closed(3);
    }
    const dispatch = bind((fd, payload) => {
      if (fd >= 4) {
        onIpc(fd, payload);
      } else if (fd <= 0 && Socket) {
        const socket = ch.stdio[-fd];
        if (!socket.destroyed) {
          if (payload) socket.destroy(payload);
          else socket._written();
        }
      } else if (fd === 0) {
        const done = pending;
        pending = null;
        done?.(payload);
      } else if (fd === 3) {
        if (deadline) clearTimeout(deadline);
        signal?.removeEventListener("abort", abort);
        // @ref LLP 0019.003#44-child-processes — waitpid and IPC reads
        // race. Drain an already closed peer before reporting its exit.
        // A live peer can be held by a grandchild and must not block us.
        if (onIpc && ch.connected && handle._ctx.ipcHungUp(id)) pendingExit = payload;
        else reportExit(payload);
      } else {
        const stream = ch.stdio[fd];
        if (Socket) {
          if (!stream.destroyed) stream._receive(payload);
        } else stream.push(payload === null ? null : pipeBuffer(payload));
      }
    });
    dispatch.child = ch;
    activeChildren.set(id, dispatch);
    proc.nextTick(() => {
      ch.emit("spawn");
      for (const stream of [ch.stdout, ch.stderr]) {
        if (Socket) stream?._pull();
        else stream?._requestRead();
      }
    });
    return ch;
  }

  // @ref LLP 0019.003#44-child-processes — launch this runtime directly.
  function fork(modulePath, args, options) {
    if (modulePath instanceof URL) modulePath = fileURLToPath(modulePath);
    if (typeof modulePath !== "string") throw invalidType("modulePath", "of type string");
    if (args != null && !Array.isArray(args)) {
      if (typeof args !== "object") throw invalidType("args", "an array or an object");
      options = args;
      args = undefined;
    }
    options ??= {};
    if (typeof options !== "object" || Array.isArray(options)) throw invalidType("options", "of type object");
    const exec = options.execPath ?? proc.execPath;
    if (exec === proc.execPath && !handle._ctx.canFork?.())
      throw Object.assign(new Error("fork requires a source executable"), {code:"ERR_METHOD_NOT_IMPLEMENTED"});
    const execArgv = options.execArgv ?? handle._ctx.forkExecArgv?.() ?? proc.execArgv;
    if (!Array.isArray(execArgv)) throw invalidType("options.execArgv", "an array");
    let stdio = options.stdio ?? (options.silent ? "pipe" : "inherit");
    if (typeof stdio === "string") stdio = [stdio, stdio, stdio, "ipc"];
    if (!Array.isArray(stdio)) throw invalidType("options.stdio", "a string or an array");
    if (!stdio.includes("ipc")) throw Object.assign(new Error("Forked processes must have an IPC channel"),
      {code:"ERR_CHILD_PROCESS_IPC_REQUIRED"});
    // @ref LLP 0019.004#3-who-can-grant — only a full-trust parent can fork another full-trust runner.
    const trust = exec === proc.execPath && !handle._ctx.getOsInfo().restricted ? ["--allow-all"] : [];
    return spawn(exec, [...trust,...execArgv, modulePath, ...(args || [])], {...options, stdio, shell:false});
  }

  function shellOptions(options) {
    return {...options, shell: typeof options?.shell === "string" ? options.shell : true};
  }
  function execSync(command, options) {
    return execFileSync(command, [], shellOptions(options));
  }
  function execFileSync(file, args, options) {
    if (!Array.isArray(args)) {
      options = args ?? options;
      args = [];
    }
    const result = spawnSync(file, args, options);
    if (options?.stdio === undefined && result.stderr?.length) proc.stderr.write(result.stderr);
    if (result.error) throw Object.assign(result.error, result);
    if (result.status !== 0) {
      let message = "Command failed: " + [file, ...args].join(" ");
      if (result.stderr?.length) message += "\n" + result.stderr;
      throw Object.assign(new Error(message), result);
    }
    return result.stdout;
  }

  function exec(command, options, callback) {
    if (typeof options === "function") { callback = options; options = undefined; }
    return execFile(command, [], shellOptions(options), callback);
  }
  function execFile(file, args, options, callback) {
    if (typeof args === "function") {
      callback = args;
      args = [];
    } else if (args != null && !Array.isArray(args)) {
      if (typeof args !== "object") throw invalidType("args", "an array or an object");
      callback = options;
      options = args;
      args = [];
    }
    args ??= [];
    if (typeof options === "function") { callback = options; options = undefined; }
    if (callback != null && typeof callback !== "function") throw invalidType("callback", "a function");
    const opts = {encoding:"utf8", ...options};
    const encoding = Buffer.isEncoding(opts.encoding) ? opts.encoding : null;
    const max = outputLimit(opts);
    const timeout = checkInt(opts.timeout ?? 0, "timeout", 0xffffffff);
    const child = spawn(file, args, {...opts, stdio:"pipe", timeout:0});
    const cmd = [file, ...args].join(" ");
    const deadline = timeout ? setTimeout(stop, timeout).unref() : null;
    let error, finished = false, stopped = false;
    const stdout = collect(child.stdout, "stdout");
    const stderr = collect(child.stderr, "stderr");

    // The callback consumes the same streams exposed to callers. Count bytes
    // per stream but preserve Node's string slicing on the overflowing chunk.
    function collect(stream, name) {
      const chunks = [];
      let size = 0;
      if (encoding) stream.setEncoding(encoding);
      stream.on("data", chunk => {
        if (stopped || finished) return;
        const length = typeof chunk === "string" ? Buffer.byteLength(chunk, stream._encoding) : chunk.byteLength;
        if (length <= max - size) {
          size += length;
          chunks.push(chunk);
          return;
        }
        chunks.push(chunk.slice(0, max - size));
        error = fsError("ERR_CHILD_PROCESS_STDIO_MAXBUFFER", name + " maxBuffer length exceeded", RangeError);
        stop();
      });
      return () => stream._encoding ? chunks.join("") : Buffer.concat(chunks);
    }
    function stop() {
      if (finished || stopped) return;
      stopped = true;
      child.stdout.destroy();
      child.stderr.destroy();
      try { child.kill(opts.killSignal ?? "SIGTERM"); }
      catch (err) { fail(err); }
    }
    function fail(err) {
      if (finished) return;
      error = err;
      child.stdout.destroy();
      child.stderr.destroy();
      finish();
    }
    function finish(code, signal) {
      if (finished) return;
      finished = true;
      if (deadline) clearTimeout(deadline);
      if (!callback) return;
      const out = stdout(), err = stderr();
      if (!error && (code !== 0 || signal !== null)) {
        error = Object.assign(new Error("Command failed: " + cmd + "\n" + err), {
          code: code < 0 ? modules["node:util"].getSystemErrorName(code) : code,
          killed: child.killed || stopped, signal,
        });
      }
      if (error) error.cmd = cmd;
      callback(error || null, out, err);
    }
    child.on("close", finish);
    child.on("error", fail);
    return child;
  }

  for (const fn of [exec, execFile]) {
    Object.defineProperty(fn, custom, {configurable:true, value(...args) {
      // Invalid options throw synchronously before the caller gets a promise.
      let resolve, reject;
      const result = new Promise((yes, no) => { resolve = yes; reject = no; });
      result.child = fn(...args, (err, stdout, stderr) => {
        if (err) reject(Object.assign(err, {stdout, stderr}));
        else resolve({stdout, stderr});
      });
      return result;
    }});
    Object.defineProperty(fn[custom],"name",{value:fn.name,configurable:true});
  }

  modules["node:child_process"] = {ChildProcess, spawnSync, execFileSync, execSync, spawn, execFile, exec, fork};
}
