// @ref LLP 0019.003#51-duplex-tcp — keep transport in Rust and stream state in JS.
export function init(host, handle) {
  const { modules, proc, Buffer, EventEmitter, normEnc } = handle._ctx;
  const { Duplex } = modules["node:stream"];
  const idleSockets = handle._ctx.idleSockets = new WeakMap();
  const tlsParents = new WeakSet();
  const endpointTypes = new WeakMap(), movedSockets = new WeakSet();
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — share defaults across import spellings.
  let autoFamily = true;
  let attemptTimeout = 500;
  const net = modules["node:net"] = {
    isIP(input) { return host.ipFamily(input); },
    isIPv4(input) { return host.ipFamily(input) === 4; },
    isIPv6(input) { return host.ipFamily(input) === 6; },
    getDefaultAutoSelectFamily() { return autoFamily; },
    setDefaultAutoSelectFamily(value) {
      if (typeof value !== "boolean") {
        const err = new TypeError('The "value" argument must be of type boolean');
        err.code = "ERR_INVALID_ARG_TYPE";
        throw err;
      }
      autoFamily = value;
    },
    getDefaultAutoSelectFamilyAttemptTimeout() { return attemptTimeout; },
    setDefaultAutoSelectFamilyAttemptTimeout(value) {
      if (typeof value !== "number") {
        const err = new TypeError('The "value" argument must be of type number');
        err.code = "ERR_INVALID_ARG_TYPE";
        throw err;
      }
      if (!Number.isInteger(value) || value < 1 || value > 0x7fffffff) {
        const err = new RangeError('The value of "value" is out of range');
        err.code = "ERR_OUT_OF_RANGE";
        throw err;
      }
      attemptTimeout = Math.max(10, value);
    },
  };

  // @ref LLP 0019.003#43-async-context — both implementations wait for
  // outstanding connections. Only TCP skips close on an inactive listener.
  handle._ctx.disposeServer = async server => {
    await new Promise((resolve, reject) => server.close(err => err ? reject(err) : resolve()));
  };
  const dc = modules["node:diagnostics_channel"];
  const serverListen = dc.tracingChannel("net.server.listen");
  const listeners = new WeakMap();
  Object.assign(handle._ctx, {listenServer, listenError, stopListening});
  if (!host.tcpListen) return;
  // @ref LLP 0019.003#42-diagnostics-channels — publish the live socket
  // at connect and after the connection listener has seen an accepted peer.
  const clientSocket = dc.channel("net.client.socket");
  const serverSocket = dc.channel("net.server.socket");
  const handles = new Map();
  const CHUNK = 65536;
  function error(code, message, Type = Error) {
    return Object.assign(new Type(message), { code });
  }
  function portNumber(value) {
    if (typeof value !== "string" && typeof value !== "number")
      throw error("ERR_INVALID_ARG_TYPE", 'The "port" argument must be of type number or string', TypeError);
    const port = Number(value);
    if (!Number.isInteger(port) || port < 0 || port > 65535 || String(value).trim() === "")
      throw error("ERR_SOCKET_BAD_PORT", "Port should be >= 0 and < 65536. Received " + value, RangeError);
    return port;
  }
  // @ref LLP 0019.003#51-duplex-tcp — DNS and TCP share result order in this VM.
  function installDns() {
    const { ADDRCONFIG, ALL, V4MAPPED } = host;
    const orders = ["verbatim", "ipv4first", "ipv6first"];
    let defaultOrder = "verbatim";
    function invalid(message) { return error("ERR_INVALID_ARG_VALUE", message, TypeError); }
    function type(name, expected) {
      return error("ERR_INVALID_ARG_TYPE", 'The "' + name + '" argument must be of type ' + expected, TypeError);
    }
    function checkOrder(order, name) {
      if (!orders.includes(order))
        throw invalid("The " + name + " must be one of: 'verbatim', 'ipv4first', 'ipv6first'. Received '" + order + "'");
      return order;
    }
    function settings(hostname, options, callbackForm) {
      if (hostname && typeof hostname !== "string") throw handle._ctx.argumentTypeError("hostname","string",hostname);
      if (hostname && hostname.includes("\0")) throw invalid("The argument 'hostname' must be a string without null bytes.");
      if (options == null) options = {};
      if (typeof options === "number") options = {family:options};
      if (typeof options !== "object") throw type("options", "object or integer");
      let { family, hints, all, order, verbatim } = options;
      family ??= 0;
      hints ??= 0;
      if (callbackForm && family === "IPv4") family = 4;
      if (callbackForm && family === "IPv6") family = 6;
      if (![0, 4, 6].includes(family)) throw invalid("The property 'options.family' must be one of: 0, 4, 6. Received " + family);
      if (typeof hints !== "number") throw type("options.hints", "number");
      if ((hints & (ADDRCONFIG | ALL | V4MAPPED)) !== hints)
        throw invalid("The argument 'hints' is invalid. Received " + hints);
      if (all != null && typeof all !== "boolean") throw type("options.all", "boolean");
      if (verbatim != null && typeof verbatim !== "boolean") throw type("options.verbatim", "boolean");
      if (order != null) checkOrder(order, "property 'options.order'");
      else order = verbatim == null ? defaultOrder : verbatim ? "verbatim" : "ipv4first";
      return { family, hints, all, order };
    }
    function failure(errno, syscall, hostname) {
      const code = ({"-22":"EINVAL", "-3001":"EAI_AGAIN", "-3002":"EAI_BADFLAGS", "-3004":"EAI_FAIL",
        "-3005":"EAI_FAMILY", "-3006":"EAI_MEMORY"})[errno] || "ENOTFOUND";
      return Object.assign(error(code, syscall + " " + code + " " + hostname), {errno, syscall, hostname});
    }
    function resolve(hostname, opts, cb) {
      const { family, hints, all, order } = opts;
      if (!hostname) {
        const err = invalid("The argument 'hostname' must be a non-empty string.");
        if (cb) throw err;
        return Promise.reject(err);
      }
      const ip = net.isIP(hostname);
      if (ip) {
        const record = {address:hostname, family:ip};
        if (!cb) return Promise.resolve(all ? [record] : record);
        if (all) proc.nextTick(cb, null, [record]);
        else proc.nextTick(cb, null, hostname, ip);
        return {};
      }
      const timing = host.dnsTiming();
      const request = host.dnsLookup(hostname, family, hints, -1).then(addresses => {
        const list = addresses.map(address => ({address, family:net.isIP(address)}));
        if (order !== "verbatim") {
          const direction = order === "ipv4first" ? 1 : -1;
          list.sort((a, b) => direction * (a.family - b.family));
        }
        timing?.("lookup",{hostname,family,hints,verbatim:order === "verbatim",order,addresses});
        return all ? list : list[0];
      }, errno => { throw failure(errno, "getaddrinfo", hostname); });
      if (!cb) return request;
      request.then(result => {
        if (all) proc.nextTick(cb, null, result);
        else proc.nextTick(cb, null, result.address, result.family);
      }, err => proc.nextTick(cb, err));
      return {};
    }
    function lookup(hostname, options, callback) {
      if (typeof options === "function") { callback = options; options = undefined; }
      if (typeof callback !== "function") throw type("callback", "function");
      return resolve(hostname, settings(hostname, options, true), callback);
    }
    function service(address, port) {
      if (arguments.length !== 2)
        throw error("ERR_MISSING_ARGS", 'The "address" and "port" arguments must be specified', TypeError);
      if (typeof address !== "string" || !net.isIP(address))
        throw invalid("The argument 'address' is invalid. Received " + modules["node:util"].inspect(address));
      if (typeof port !== "string" && typeof port !== "number")
        throw error("ERR_SOCKET_BAD_PORT","Port should be >= 0 and < 65536",RangeError);
      port = portNumber(port);
      const timing = host.dnsTiming();
      return host.dnsLookup(address, 0, 0, port).then(
        ([hostname, service]) => {
          timing?.("lookupService",{host:address,port,hostname,service});
          return {hostname, service};
        },
        errno => { throw failure(errno, "getnameinfo", address); });
    }
    function lookupService(address, port, callback) {
      if (arguments.length !== 3)
        throw error("ERR_MISSING_ARGS", 'The "address", "port", and "callback" arguments must be specified', TypeError);
      if (typeof callback !== "function") throw type("callback", "function");
      service(address, port).then(
        result => proc.nextTick(callback, null, result.hostname, result.service),
        err => proc.nextTick(callback, err));
      return {};
    }
    const common = {
      getDefaultResultOrder() { return defaultOrder; },
      setDefaultResultOrder(order) { defaultOrder = checkOrder(order, "argument 'dnsOrder'"); },
    };
    for (const key of ("NODATA FORMERR SERVFAIL NOTFOUND NOTIMP REFUSED BADQUERY BADNAME BADFAMILY BADRESP CONNREFUSED " +
      "TIMEOUT EOF FILE NOMEM DESTRUCTION BADSTR BADFLAGS NONAME BADHINTS NOTINITIALIZED LOADIPHLPAPI ADDRGETNETWORKPARAMS CANCELLED").split(" "))
      common[key] = key === "EOF" ? key : "E" + key;
    const promises = modules["node:dns/promises"] = {
      ...common,
      lookup(hostname, options) { return resolve(hostname, settings(hostname, options, false)); },
      lookupService: service,
    };
    const custom = Symbol.for("nodejs.util.promisify.custom");
    lookup[custom] = promises.lookup;
    lookupService[custom] = promises.lookupService;
    return modules["node:dns"] = { ...common, ADDRCONFIG, ALL, V4MAPPED, lookup, lookupService, promises };
  }
  const dns = host.dnsLookup ? installDns() : null;
  function options(args) {
    const first = args[0];
    if (first && typeof first === "object") return first;
    if (typeof first === "string" && !(Number(first) >= 0))
      return {path:first, backlog:args[1]};
    const host = typeof args[1] === "string" ? args[1] : undefined;
    return {port: first, host, backlog: host === undefined ? args[1] : args[2]};
  }
  function callback(args) {
    return typeof args[args.length - 1] === "function" ? args.pop() : undefined;
  }
  function family(address) { return address === undefined ? undefined : address.includes(":") ? "IPv6" : "IPv4"; }
  function socketPath(value) {
    if (typeof value !== "string")
      throw error("ERR_INVALID_ARG_TYPE", 'The "path" argument must be a string', TypeError);
    if (!value || value.includes("\0"))
      throw error("ERR_INVALID_ARG_VALUE", "Invalid socket path", TypeError);
    return value;
  }
  function pipeOptions(opts) {
    return { path:socketPath(opts.path), backlog:Number(opts.backlog) || 511,
      mode:(opts.readableAll ? 0o444 : 0) | (opts.writableAll ? 0o222 : 0) };
  }
  function pipeError(err, path) {
    const {syscall} = err;
    let {code, errno} = err;
    if (syscall === "listen" && code === "ENOENT") { code = "EACCES"; errno = -13; }
    const description = {EADDRINUSE:"address already in use", EACCES:"permission denied", EINVAL:"invalid argument"}[code];
    const detail = syscall === "listen" && description ? ": " + description : "";
    const out = Object.assign(error(code, syscall + " " + code + detail + " " + path),
      {errno, syscall, address:path});
    if (syscall === "listen") out.port = -1;
    return out;
  }
  function local(info) {
    return { address: info.address, family: family(info.address), port: info.port };
  }
  function handleRef(target, refed) {
    target._refed = refed;
    if (target._id) host.tcpRef(target._id, refed);
    else target._handle?.setRef?.(refed);
    return target;
  }
  // @ref LLP 0019.004#6-how-an-agent-fixes-a-denial — let callers attach the socket error listener.
  function connectHandle(socket, ...args) {
    try {
      bindHandle(socket, host.tcpConnect(...args));
    } catch (err) {
      if (err.code !== "ERR_ACCESS_DENIED") throw err;
      proc.nextTick(() => socket.destroy(err));
    }
  }
  function bindHandle(target, id) {
    target._id = id;
    if (target instanceof Socket && !target._handle) target._handle = new SocketHandle(target);
    const dispatch = handle._ctx.bindContext((kind,value) => deliver(target,id,kind,value));
    handles.set(id, {target,dispatch});
    if (!target._refed) host.tcpRef(id, false);
  }
  function watchAbort(target, signal, fn) {
    if (!signal) return;
    if (signal.aborted) proc.nextTick(fn);
    else {
      signal.addEventListener("abort", fn, {once:true});
      target.once("close", () => signal.removeEventListener("abort", fn));
    }
  }
  function checkSignal(signal) {
    if (signal !== undefined && (typeof signal?.aborted !== "boolean" ||
        typeof signal.addEventListener !== "function" || typeof signal.removeEventListener !== "function"))
      throw error("ERR_INVALID_ARG_TYPE", 'The "options.signal" property must be an AbortSignal', TypeError);
  }
  // @ref LLP 0019.003#51-duplex-tcp — each listen owns its pending
  // lookup and abort listener, even when a previous bind is draining.
  function stopListening(server, failed = false) {
    handle._ctx.clusterServers?.get(server)?.release();
    const state = listeners.get(server);
    if (!state) return false;
    listeners.delete(server);
    if (state.signal && !state.signal.aborted) {
      const cleanup = () => state.signal.removeEventListener("abort", state.abort);
      if (failed) cleanup();
      else server.once("close", cleanup);
    }
    return true;
  }
  function listenServer(server, transport, args) {
    if (server.listening || listeners.has(server))
      throw error("ERR_SERVER_ALREADY_LISTEN", "Listen method has been called more than once without closing.");
    const cb = callback(args);
    const opts = options(args);
    // @ref LLP 0019.003#51-duplex-tcp — a descriptor selects the endpoint.
    // Never coerce a fractional or oversized value into a different file.
    const fd = opts.fd;
    const inherited = typeof fd === "number" && fd >= 0;
    if (serverListen.asyncStart.hasSubscribers) serverListen.asyncStart.publish({server, options:opts});
    if (opts.handle != null)
      throw error("ERR_NOT_IMPLEMENTED", "Cannot adopt an existing listener");
    const missing = !("port" in opts) && !("path" in opts);
    if (!inherited && (missing || (!("port" in opts) && (typeof opts.path !== "string" || !opts.path)) ||
        (opts.port != null && !["number","string"].includes(typeof opts.port)))) {
      const detail = missing ? 'must have the property "port" or "path"' : "is invalid";
      throw error("ERR_INVALID_ARG_VALUE", "The argument 'options' " + detail +
        ". Received " + modules["node:util"].inspect(opts), TypeError);
    }
    const signal = opts.signal;
    checkSignal(signal);
    const pipe = !inherited && opts.port == null && opts.path != null ? pipeOptions(opts) : null;
    if (pipe && !host.tcpListen)
      throw error("ERR_NOT_IMPLEMENTED", "Local sockets require standalone networking");
    const port = inherited ? 0 : portNumber(opts.port ?? 0);
    let hostname = inherited ? "" : pipe?.path ?? opts.host ?? "";
    if (typeof hostname !== "string") throw error("ERR_INVALID_ARG_TYPE", "Invalid hostname", TypeError);
    if (hostname.includes("\0")) throw error("ERR_INVALID_ARG_VALUE", "Invalid hostname", TypeError);
    const lookup = !pipe && !!hostname;
    if (!pipe && transport === "http" && (!hostname || hostname === "localhost")) hostname = "127.0.0.1";
    const backlog = pipe?.backlog ?? (Number(opts.backlog) || 511);
    const ipv6Only = !!opts.ipv6Only;
    const reusePort = !!opts.reusePort;
    const shared = handle._ctx.clusterListen && !opts.exclusive && !reusePort;
    const state = {signal, abort() { if (listeners.get(server) === state) server.close(); }};
    if (signal?.aborted) proc.nextTick(state.abort);
    else signal?.addEventListener("abort", state.abort, {once:true});
    listeners.set(server, state);
    if (cb) server.once("listening", cb);
    function ready(err, binding) {
      if (listeners.get(server) !== state) return;
      // An inherited Unix listener has no public address. The primary
      // still selected a pipe driver, without transferring a socket name.
      const local = binding?.address;
      server._listen({port:local?.port ?? port, hostname:local?.address ?? hostname,
        backlog, ipv6Only, reusePort, clusterToken:binding?.token,
        pipe:binding?.address === null ? {path:""} : pipe,
        fd:inherited && !binding ? fd : undefined}, err);
    }
    function start() {
      if (listeners.get(server) !== state) return;
      if (inherited && (!Number.isInteger(fd) || fd > 0x7fffffff))
        return ready(Object.assign(error("EINVAL","listen EINVAL: invalid argument"), {errno:-22,syscall:"listen"}));
      if (!shared) return ready();
      // Only the socket options cross IPC. Cancellation belongs to this worker.
      const bind = inherited ? {fd} : pipe
        ? {path:pipe.path, readableAll:!!(pipe.mode & 0o444), writableAll:!!(pipe.mode & 0o222)}
        : {host:hostname, port, ipv6Only};
      handle._ctx.clusterListen(server, transport, {...bind, backlog}, ready);
    }
    if (lookup) proc.nextTick(start);
    else start();
    return server;
  }
  function listenError(server, err, {pipe, hostname, port, fd}) {
    stopListening(server, true);
    if (fd !== undefined) {
      err.address = null;
      if (err.code === "EINVAL") err.message = "listen EINVAL: invalid argument";
    } else if (pipe && err.syscall === "listen") err = pipeError(err, pipe.path);
    else if (!pipe) {
      err.address = hostname || "0.0.0.0";
      if (port) err.port = port;
      if (err.code === "ENOTSUP")
        err.message = "listen ENOTSUP: operation not supported on socket " + err.address + (port ? ":" + port : "");
    }
    if (serverListen.error.hasSubscribers) serverListen.error.publish({server, error:err});
    proc.nextTick(() => server.emit("error", err));
  }
  function checkList(list) {
    if (list != null && !net.BlockList.isBlockList(list))
      throw error("ERR_INVALID_ARG_TYPE", "options.blockList must be a net.BlockList", TypeError);
    return list ?? undefined;
  }
  function waterMark(n) {
    if (n === undefined) return CHUNK;
    if (!Number.isInteger(n) || n < 0) throw error("ERR_INVALID_ARG_VALUE", "Invalid highWaterMark", TypeError);
    return n;
  }

  // @ref LLP 0019.003#51-duplex-tcp — use the OS default for an
  // unbounded delay, including one supplied by an HTTP agent.
  const keepAliveDelay = ms => ~~(Math.max(0, ms) / 1000);
  // @ref LLP 0019.003#51-duplex-tcp — keep a JS handle for this socket
  // lifetime while individual TCP attempts acquire different host IDs.
  class SocketHandle {
    #socket;
    constructor(socket) { this.#socket = socket; }
    readStart(size) { return host.tcpRead(this.#socket._id, size) ? 0 : -1; }
    write(bytes) { return host.tcpWrite(this.#socket._id, bytes); }
    shutdown() { return host.tcpWrite(this.#socket._id, null); }
    setNoDelay(value) {
      const socket = this.#socket;
      if (socket._handle === this && !socket.pending) return host.tcpOptions(socket._id, !!value);
    }
    setKeepAlive(value, seconds, interval, count) {
      const socket = this.#socket;
      if (socket._handle === this && !socket.pending)
        return host.tcpOptions(socket._id, undefined, !!value, seconds, interval, count);
    }
    close(callback) {
      const socket = this.#socket;
      if (socket._handle !== this || socket.closed) {
        if (callback) proc.nextTick(callback);
        return;
      }
      if (!socket.destroyed) {
        if (callback) socket.once("close", callback);
        socket.destroy();
        return;
      }
      socket._onHandleClose = callback;
      host.tcpClose(socket._id, !!socket._resetPeer);
    }
  }
  function onReadableStreamEnd() {
    if (idleSockets.has(this)) return this.destroy();
    if (!this.allowHalfOpen && !this.writableEnded) proc.nextTick(() => {
      // @ref LLP 0019.003#52-http-client — the TLS writer still owes
      // the peer its final record. Its pipe will end the parent.
      if (!this.destroyed && !this.writableEnded && !tlsParents.has(this)) this.end();
    });
  }
  class SocketImpl extends Duplex {
    constructor(opts) {
      super();
      SocketImpl.initialize.call(this, opts);
    }
    static initialize(opts = {}) {
      if (typeof opts === "number") opts = {fd:opts};
      checkSignal(opts.signal);
      this.blockList = checkList(opts.blockList);
      for (const key of ["objectMode","readableObjectMode","writableObjectMode"]) {
        if (opts[key]) throw error("ERR_INVALID_ARG_VALUE",
          "The property 'options." + key + "' is not supported. Received " + String(opts[key]), TypeError);
      }
      this.allowHalfOpen = !!opts.allowHalfOpen;
      this.readableHighWaterMark = waterMark(opts.highWaterMark ?? opts.readableHighWaterMark);
      this.writableHighWaterMark = waterMark(opts.highWaterMark ?? opts.writableHighWaterMark);
      endpointTypes.set(this,"Socket");
      this._queuedStream = true;
      this._refed = true;
      this._noDelay = !!opts.noDelay;
      this._keepAlive = !!opts.keepAlive;
      this._keepAliveDelay = keepAliveDelay(opts.keepAliveInitialDelay);
      this._reset();
      this.on("end", onReadableStreamEnd);
      if (opts.fd !== undefined) {
        const fd = opts.fd;
        if (typeof fd !== "number") throw error("ERR_INVALID_ARG_TYPE", "fd must be a number", TypeError);
        if (!Number.isInteger(fd) || fd < 0 || fd > 0x7fffffff)
          throw error("ERR_OUT_OF_RANGE", "fd is out of range", RangeError);
        const info = host.tcpAdopt?.(fd);
        if (!info) throw error("ERR_INVALID_FD_TYPE", "Unsupported fd type: UNKNOWN", TypeError);
        bindHandle(this, info.id);
        this._open(info, true);
        if (opts.readable === false) {
          this.readable = false;
          this.readableEnded = this._ended = this._eof = true;
        }
        if (opts.writable === false) {
          this.writable = false;
          this.writableEnded = this.writableFinished = true;
        }
        this._pull();
      }
      watchAbort(this, opts.signal, () => {
        const err = error("ABORT_ERR", "The operation was aborted");
        err.name = "AbortError";
        err.cause = opts.signal.reason;
        this.destroy(err);
      });
    }
    _reset() {
      movedSockets.delete(this);
      this._id = 0;
      this._handle = null;
      this.connecting = this.destroyed = this.closed = this._hadError = this._writeErrorEmitted = false;
      this.readable = this.writable = true;
      this.readableEnded = this.writableEnded = this.writableFinished = false;
      this._reading = this._eof = this._ended = this._paused = false;
      this.readableFlowing = this.listenerCount("data") ? true : null;
      this._resetPeer = false;
      this._lookup = this._dial = this._nativeLookup = null;
      delete this.autoSelectFamilyAttemptedAddresses;
      this.readableBuffer.length = 0;
      this._outgoing = [];
      this._inFlight = this.writableNeedDrain = this._finSent = false;
      this.readableLength = this.writableLength = this.writableCorked = 0;
      this.bytesRead = this.bytesWritten = 0;
      this.localAddress = this.localFamily = this.localPort = undefined;
      this.remoteAddress = this.remoteFamily = this.remotePort = undefined;
    }
    get readableEncoding() { return this._encoding; }
    get _connecting() { return this.connecting; }
    get pending() { return !this._handle || this.connecting || this.destroyed; }
    get readyState() {
      if (this.connecting) return "opening";
      if (this.readable) return this.writable ? "open" : "readOnly";
      return this.writable ? "writeOnly" : "closed";
    }
    get bufferSize() { return this._handle ? this.writableLength : undefined; }
    address() {
      return this.localAddress ? {address:this.localAddress, port:this.localPort, family:this.localFamily} : {};
    }
    ref() { return handleRef(this, true); }
    unref() { return handleRef(this, false); }
    connect(...args) {
      if (this._handle || this.connecting) throw error("ERR_SOCKET_ALREADY_BOUND", "Socket is already connected");
      const cb = callback(args);
      const opts = options(args);
      if (opts.fd !== undefined && opts.fd >= 0)
        throw error("ERR_NOT_IMPLEMENTED", "Cannot connect an existing descriptor");
      if (clientSocket.hasSubscribers) clientSocket.publish({socket:this});
      // A local socket can carry HTTP options including a host and port.
      // Never resolve that host or select a TCP address as a fallback.
      if (opts.path != null) {
        const path = socketPath(opts.path);
        if (this.destroyed) this._reset();
        this.connecting = true;
        this._path = path;
        if (cb) this.once("connect", cb);
        if (opts.timeout) this.setTimeout(opts.timeout);
        connectHandle(this, "", 0, "", 0, 0, this._tlsName, this._tlsName && handle._ctx.tlsForSocket(this), path, this._alpn);
        return this;
      }
      if (opts.port === undefined) throw error("ERR_MISSING_ARGS", 'The "options" or "port" or "path" argument must be specified', TypeError);
      const port = portNumber(opts.port);
      const hostname = opts.host || "localhost";
      const localPort = opts.localPort === undefined ? 0 : portNumber(opts.localPort);
      const family = opts.family === "IPv6" ? 6 : opts.family === "IPv4" ? 4 : opts.family || 0;
      if (![0,4,6].includes(family)) throw error("ERR_INVALID_ARG_VALUE", "Invalid IP family", TypeError);
      if (typeof hostname !== "string") throw error("ERR_INVALID_ARG_TYPE", "Invalid hostname", TypeError);
      if (hostname.includes("\0")) throw error("ERR_INVALID_ARG_VALUE",
        "The property 'options.host' must be a string without null bytes.", TypeError);
      if (opts.localAddress && !net.isIP(opts.localAddress))
        throw error("ERR_INVALID_IP_ADDRESS", "Invalid localAddress", TypeError);
      const lookup = net.isIP(hostname) ? null : opts.lookup ?? dns?.lookup;
      if (lookup != null && typeof lookup !== "function")
        throw error("ERR_INVALID_ARG_TYPE", "lookup must be a function", TypeError);
      const auto = opts.autoSelectFamily ?? autoFamily;
      const limit = opts.autoSelectFamilyAttemptTimeout ?? attemptTimeout;
      if (typeof auto !== "boolean" || typeof limit !== "number")
        throw error("ERR_INVALID_ARG_TYPE", "Invalid family selection option", TypeError);
      if (!Number.isInteger(limit) || limit < 1 || limit > 0x7fffffff)
        throw error("ERR_OUT_OF_RANGE", "Invalid connection attempt timeout", RangeError);
      if (this.destroyed) this._reset();
      this.connecting = true;
      this._path = undefined;
      this._handle = new SocketHandle(this);
      this._host = hostname;
      this._port = port;
      if (cb) this.once("connect", cb);
      if (opts.noDelay !== undefined) this._noDelay = !!opts.noDelay;
      if (opts.keepAlive !== undefined) this._keepAlive = !!opts.keepAlive;
      if (opts.keepAliveInitialDelay !== undefined) this._keepAliveDelay = keepAliveDelay(opts.keepAliveInitialDelay);
      if (opts.timeout) this.setTimeout(opts.timeout);
      // @ref LLP 0019.003#51-duplex-tcp — lookup and attempt listeners
      // can synchronously destroy the socket. Only the current lookup may
      // start the first attempt, including after a close and reconnect.
      const query = this._lookup = {family, hints:opts.hints || 0};
      const multiple = !family && !opts.localAddress && auto;
      if (multiple) query.all = true;
      const start = candidates => {
        this._lookup = null;
        this._dial = {
          candidates, index:0, errors:[], local:opts.localAddress || "", localPort, limit,
        };
        if (candidates.length > 1) this.autoSelectFamilyAttemptedAddresses = [];
        this._tryAddress();
      };
      if (net.isIP(hostname)) {
        proc.nextTick(() => {
          if (this._lookup === query && !this.destroyed) start([hostname]);
        });
        return this;
      }
      const resolved = (err, result, version) => {
        if (this._lookup !== query || this.destroyed) return;
        this._lookup = null;
        if (err) {
          this.emit("lookup", err, undefined, undefined, hostname);
          this.destroy(err);
          return;
        }
        const records = multiple ? result : [{address:result, family:version}];
        const first = new Set(), second = new Set();
        let preferred;
        if (Array.isArray(records)) {
          for (const record of records) {
            const ip = record?.address, kind = record?.family;
            this.emit("lookup", null, ip, kind, hostname);
            if (this.destroyed) return;
            if (typeof ip !== "string" || !kind || net.isIP(ip) !== kind) continue;
            preferred ??= kind;
            (kind === preferred ? first : second).add(ip);
          }
        }
        if (!first.size) {
          const record = records?.[0];
          const ip = record?.address;
          const why = typeof ip === "string" && net.isIP(ip)
            ? Object.assign(error("ERR_INVALID_ADDRESS_FAMILY",
              "Invalid address family: " + record.family + " " + hostname + ":" + port, RangeError),
              {host:hostname, port})
            : error("ERR_INVALID_IP_ADDRESS", "Invalid IP address: " + ip, TypeError);
          this.destroy(why);
          return;
        }
        const a = [...first], b = [...second], candidates = [];
        for (let i = 0; i < a.length || i < b.length; i++) {
          if (i < a.length) candidates.push(a[i]);
          if (i < b.length) candidates.push(b[i]);
        }
        start(candidates);
      };
      if (lookup) lookup(hostname, query, resolved);
      else {
        this._nativeLookup = ips => {
          const records = ips.map(address => ({address, family:net.isIP(address)}))
            .filter(record => !family || record.family === family);
          if (!records.length) resolved(error("ENOTFOUND", "getaddrinfo ENOTFOUND " + hostname));
          else if (multiple) resolved(null, records);
          else resolved(null, records[0].address, records[0].family);
        };
        connectHandle(this, hostname);
      }
      return this;
    }
    _tryAddress() {
      const dial = this._dial;
      const {candidates, local, localPort, errors} = dial;
      const port = this._port;
      while (!this.destroyed && dial.index < candidates.length) {
        const address = candidates[dial.index++];
        const kind = net.isIP(address);
        const multiple = candidates.length > 1;
        if (this.blockList?.check(address, "ipv" + kind)) {
          const blocked = error("ERR_IP_BLOCKED", "IP(" + address + ") is blocked by net.BlockList");
          if (!multiple) {
            this.emit("connectionAttempt", address, port, kind);
            this.destroy(blocked);
            return;
          }
          errors.push(blocked);
          this.emit("connectionAttemptFailed", address, port, kind, blocked);
          continue;
        }
        this.emit("connectionAttempt", address, port, kind);
        if (this.destroyed) return;
        if (multiple) this.autoSelectFamilyAttemptedAddresses.push(address + ":" + port);
        const timeout = dial.index < candidates.length ? dial.limit : 0;
        connectHandle(this, address, port, local, localPort, timeout,
          this._tlsName, this._tlsName && handle._ctx.tlsForSocket(this), undefined, this._alpn);
        return;
      }
      if (!this.destroyed) {
        const failure = new AggregateError(errors);
        failure.code = errors[0].code;
        this.destroy(failure);
      }
    }
    _attemptFailed(err) {
      const dial = this._dial;
      const address = dial.candidates[dial.index - 1], port = this._port;
      err.address = address;
      err.port = port;
      err.message = "connect " + err.code + " " + address + ":" + port;
      if (err.code === "ETIMEDOUT" && dial.index < dial.candidates.length)
        this.emit("connectionAttemptTimeout", address, port, net.isIP(address));
      else this.emit("connectionAttemptFailed", address, port, net.isIP(address), err);
      if (this.destroyed) return;
      if (dial.candidates.length === 1) this.destroy(err);
      else {
        dial.errors.push(err);
        this._tryAddress();
      }
    }
    _open(info, accepted) {
      this._dial = null;
      this.localAddress = info.address;
      this.localFamily = family(info.address);
      this.localPort = info.port;
      this.remoteAddress = info.remoteAddress;
      this.remoteFamily = family(info.remoteAddress);
      this.remotePort = info.remotePort;
      this.connecting = false;
      this._options(this._noDelay, this._keepAlive);
      this._touch();
      if (!accepted) {
        if (info.version) this._negotiated(info);
        this.emit("connect");
        if (!this.destroyed && this.encrypted) this.emit("secureConnect");
        if (!this.destroyed) this.emit("ready");
      }
      this._flush();
      // @ref LLP 0019.003#44-child-processes — let the connection
      // callback send the socket before the first read can consume bytes.
      if (!accepted) this._pull();
    }
    _options(delay, keepAlive) {
      if (delay) this._handle.setNoDelay?.(this._noDelay);
      if (keepAlive) this._handle.setKeepAlive?.(this._keepAlive, this._keepAliveDelay,
        this._keepAliveInterval, this._keepAliveCount);
    }
    setNoDelay(value) {
      value = value === undefined || !!value;
      if (this._noDelay === value) return this;
      this._noDelay = value;
      if (!this.pending) this._options(true, false);
      return this;
    }
    setKeepAlive(enable, delay, interval, count) {
      if (enable !== null && typeof enable === "object") {
        const opts = enable;
        enable = opts.enable;
        delay = opts.initialDelay;
        interval = opts.interval;
        count = opts.count;
      }
      enable = !!enable;
      delay = keepAliveDelay(delay);
      if (interval !== undefined) interval = ~~(interval / 1000);
      if (enable === this._keepAlive && (!enable ||
          (delay === this._keepAliveDelay && interval === this._keepAliveInterval &&
           count === this._keepAliveCount))) return this;
      this._keepAlive = enable;
      this._keepAliveDelay = delay;
      this._keepAliveInterval = interval;
      this._keepAliveCount = count;
      if (!this.pending) this._options(false, true);
      return this;
    }
    setTimeout(ms, cb) {
      if (typeof ms !== "number") throw error("ERR_INVALID_ARG_TYPE", "Timeout must be a number", TypeError);
      if (!Number.isFinite(ms) || ms < 0) throw error("ERR_OUT_OF_RANGE", "Invalid timeout", RangeError);
      this.timeout = ms;
      if (cb) {
        if (ms === 0) this.off("timeout", cb);
        else this.once("timeout", cb);
      }
      this._touch();
      return this;
    }
    _touch() {
      if (this._timer) {
        clearTimeout(this._timer);
        this._timer = undefined;
      }
      if (this.timeout && !this.destroyed)
        this._timer = setTimeout(() => this.emit("timeout"), this.timeout).unref();
    }
    on(type, fn) {
      EventEmitter.prototype.on.call(this, type, fn);
      if (type === "data" && this.readableFlowing === null) this.resume();
      if (type === "readable") {
        if (this.readableFlowing === null) this.readableFlowing = false;
        if (this.readableLength) proc.nextTick(() => this.emit("readable"));
        this._pull();
      }
      return this;
    }
    setEncoding(encoding) {
      this._encoding = normEnc(encoding);
      const decoder = this._decoder = new modules["node:string_decoder"].StringDecoder(this._encoding);
      if (this.readableBuffer.length) {
        let result = "";
        for (const chunk of this.readableBuffer) result += decoder.write(chunk);
        this.readableBuffer.length = 0;
        if (result) this.readableBuffer.push(result);
        this.readableLength = result.length;
      }
      return this;
    }
    pause() {
      this._paused = true;
      if (this.readableFlowing !== false) {
        this.readableFlowing = false;
        this.emit("pause");
      }
      return this;
    }
    isPaused() { return this.readableFlowing === false; }
    resume() {
      this._paused = false;
      if (this.readableFlowing !== true) {
        this.readableFlowing = true;
        proc.nextTick(() => {
          if (!this.readableFlowing || this.destroyed) return;
          this.emit("resume");
          this._flow();
        });
      }
      return this;
    }
    _pull() {
      // @ref LLP 0019.003#51-duplex-tcp — this is the socket equivalent
      // of Readable._read. Let subclass pushes flow after the first pull.
      this._syncRead = false;
      if (this.pending || this._reading || this._eof || this._paused) return;
      const space = this.readableHighWaterMark - this.readableLength;
      if (space <= 0 && this.readableLength) return;
      this._reading = this._handle.readStart(Math.min(space || CHUNK, CHUNK)) === 0;
    }
    // Upgrade consumers can put bytes read past the HTTP headers back on this socket.
    _afterUnshift() {
      proc.nextTick(() => {
        if (this.destroyed || !this.readableLength) return;
        if (this.listenerCount("readable")) this.emit("readable");
        this._flow();
      });
    }
    _flow() {
      while (this.readableFlowing && this.readableBuffer.length && !this.destroyed) {
        const chunk = this.readableBuffer.shift();
        this.readableLength -= chunk.length;
        this.emit("data", chunk);
      }
      if (this._eof && !this.readableLength) this._endRead();
      else this._pull();
    }
    _receive(bytes) {
      this._reading = false;
      this._touch();
      let chunk;
      if (bytes) {
        this.bytesRead += bytes.byteLength;
        chunk = this._decoder ? this._decoder.write(bytes) : Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      } else {
        this._eof = true;
        if (this._decoder) chunk = this._decoder.end();
      }
      if (chunk?.length) {
        this.readableBuffer.push(chunk);
        this.readableLength += chunk.length;
      }
      if ((this.readableLength || this._eof) && this.listenerCount("readable")) this.emit("readable");
      this._flow();
    }
    read(size) {
      if (size === 0 || !this.readableLength || this.destroyed) {
        if (this._eof && !this.readableLength && !this.readableEnded)
          proc.nextTick(() => this._endRead());
        else if (!this.destroyed) this._pull();
        return null;
      }
      if (size > this.readableLength && !this._eof) {
        this.readableHighWaterMark = Math.max(this.readableHighWaterMark, size);
        this._pull();
        return null;
      }
      const count = Math.min(size ?? this.readableLength, this.readableLength);
      const all = this._decoder ? this.readableBuffer.join("") : Buffer.concat(this.readableBuffer);
      this.readableBuffer.length = 0;
      if (count < all.length) this.readableBuffer.push(all.slice(count));
      this.readableLength -= count;
      this._pull();
      if (this._eof && !this.readableLength) proc.nextTick(() => this._endRead());
      return this._consume(all.slice(0, count));
    }
    _endRead() {
      if (this.readableEnded || this.destroyed) return;
      this._ended = this.readableEnded = true;
      this.readable = false;
      this.emit("end");
      if (this.writableFinished) this.destroy();
    }
    cork() { this.writableCorked++; }
    uncork() {
      if (this.writableCorked) this.writableCorked--;
      this._flush();
    }
    write(chunk, encoding, cb) {
      if (typeof encoding === "function") { cb = encoding; encoding = undefined; }
      if (typeof chunk === "string") chunk = Buffer.from(chunk, encoding);
      else if (!ArrayBuffer.isView(chunk)) throw error("ERR_INVALID_ARG_TYPE", "Expected a string or byte array", TypeError);
      else if (!Buffer.isBuffer(chunk)) chunk = Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
      if (movedSockets.has(this)) {
        if (cb) proc.nextTick(cb,error("ERR_STREAM_DESTROYED","Cannot call write after a stream was destroyed"));
        return false;
      }
      if (this.writableEnded || this.destroyed || (!this._handle && !this.connecting)) {
        const err = this.writableEnded ? error("ERR_STREAM_WRITE_AFTER_END", "write after end") :
          error("ERR_SOCKET_CLOSED", "Socket is closed");
        proc.nextTick(() => { if (cb) cb(err); this.destroy(err); });
        return false;
      }
      this.bytesWritten += chunk.byteLength;
      this.writableLength += chunk.byteLength;
      // Child streams deliver events in the spawn context. A queued
      // write completes in the context of its own caller.
      if (cb && !this._id && !this.connecting) cb = handle._ctx.bindContext(cb);
      this._outgoing.push({chunk, cb, offset:0});
      if (this.writableLength >= this.writableHighWaterMark) this.writableNeedDrain = true;
      this._flush();
      return !this.writableNeedDrain;
    }
    _flush() {
      if (this.pending || this.writableCorked || this._inFlight || this._finSent) return;
      if (!this._outgoing.length) {
        if (this.writableEnded) {
          this._finSent = this._handle.shutdown();
        }
        return;
      }
      const item = this._outgoing[0];
      const end = Math.min(item.offset + CHUNK, item.chunk.length);
      const data = item.chunk.subarray(item.offset, end);
      this._inFlight = this._handle.write(data);
      item.offset = end;
    }
    _written() {
      this._touch();
      this._inFlight = false;
      const item = this._outgoing[0];
      if (item.offset === item.chunk.length) {
        this._outgoing.shift();
        this.writableLength -= item.chunk.length;
        if (this.writableNeedDrain && !this.writableLength && !this.writableEnded) {
          this.writableNeedDrain = false;
          this.emit("drain");
        }
        if (item.cb) item.cb();
      }
      this._flush();
    }
    end(chunk, encoding, cb) {
      if (typeof chunk === "function") { cb = chunk; chunk = undefined; }
      if (typeof encoding === "function") { cb = encoding; encoding = undefined; }
      if (chunk != null) this.write(chunk, encoding);
      if (cb) {
        if (this.writableFinished) proc.nextTick(cb);
        else this.once("finish", cb);
      }
      if (this.writableEnded || this.destroyed) return this;
      this.writableEnded = true;
      this.writable = false;
      this.writableCorked = 0;
      if (!this._handle && !this.connecting) proc.nextTick(() => this._finished());
      else this._flush();
      return this;
    }
    _finished() {
      if (this.writableFinished || this.destroyed) return;
      this.writableFinished = true;
      this.writableNeedDrain = false;
      this.emit("finish");
      if (this.readableEnded || !this._handle) this.destroy();
    }
    destroySoon() {
      if (this.writableFinished) this.destroy();
      else this.end(() => this.destroy());
    }
    resetAndDestroy() { this._resetPeer = true; return this.destroy(); }
    // @ref LLP 0019.003#44-child-processes — stream consumers wrap this
    // hook to distinguish automatic stdin cleanup from an early abort.
    _destroy(err, done) {
      if (this._id) this._handle.close(() => this._closed());
      done(err);
    }
    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this.connecting = this.readable = this.writable = false;
      if (this._timer) clearTimeout(this._timer);
      this._lookup = this._dial = this._nativeLookup = null;
      this._hadError = !!err;
      const writes = this._outgoing;
      this._outgoing = [];
      this.readableBuffer.length = 0;
      this.writableLength = this.readableLength = 0;
      let finished = false;
      const done = failure => {
        if (finished) return;
        finished = true;
        this._hadError = !!failure;
        proc.nextTick(() => {
          for (const item of writes) {
            if (item.cb) item.cb(failure || error("ERR_STREAM_DESTROYED", "Socket was destroyed"));
          }
          if (failure) { this._writeErrorEmitted = true; this.emit("error", failure); }
          if (!this._id) this._closed();
        });
      };
      try { this._destroy(err ?? null, done); }
      catch (failure) { done(failure); }
      return this;
    }
    _closed() {
      if (this.closed) return;
      this.closed = true;
      tlsParents.delete(this);
      this._id = 0;
      this._handle = null;
      this.emit("close", this._hadError);
      // The underlying socket owns the server's one connection slot.
      if (this.server && this.server !== this._parent?.server) this.server._disconnected(this);
    }
  }

  class ServerImpl extends EventEmitter {
    // @ref LLP 0019.003#51-duplex-tcp — an async connection listener
    // belongs to one accepted socket. Leave the listening socket open.
    [EventEmitter.captureRejectionSymbol](err,event,socket) {
      if (event === "connection") socket.destroy(err);
      else this.emit("error",err);
    }
    constructor(opts, listener) {
      super();
      ServerImpl.initialize.call(this, opts, listener);
    }
    static initialize(opts = {}, listener) {
      if (typeof opts === "function") { listener = opts; opts = {}; }
      this._opts = opts || {};
      this.blockList = checkList(this._opts.blockList);
      endpointTypes.set(this,"Server");
      this.highWaterMark = waterMark(this._opts.highWaterMark);
      this.noDelay = !!this._opts.noDelay;
      this.keepAlive = !!this._opts.keepAlive;
      this.keepAliveInitialDelay = keepAliveDelay(this._opts.keepAliveInitialDelay);
      this.allowHalfOpen = !!this._opts.allowHalfOpen;
      this.pauseOnConnect = !!this._opts.pauseOnConnect;
      this.listening = false;
      this._refed = true;
      this._connections = 0;
      this._id = 0;
      if (listener) this.on("connection", listener);
    }
    ref() { return handleRef(this, true); }
    unref() { return handleRef(this, false); }
    address() { return typeof this._address === "string" ? this._address : this._address ? {...this._address} : null; }
    getConnections(cb) {
      let count = this._connections;
      const peers = this._workers?.slice() ?? [];
      let pending = peers.length;
      if (!pending) proc.nextTick(cb,null,count);
      for (const peer of peers) peer.count((err,n) => {
        if (!pending) return;
        if (err) {
          pending = 0;
          proc.nextTick(cb,err);
        } else {
          count += n;
          if (!--pending) proc.nextTick(cb,null,count);
        }
      });
      return this;
    }
    [Symbol.asyncDispose]() { return this.listening ? handle._ctx.disposeServer(this) : Promise.resolve(); }
    listen(...args) { return listenServer(this, "tcp", args); }
    _listen(opts, failure) {
      let info;
      const {port, hostname, pipe, backlog, ipv6Only, clusterToken, reusePort} = opts;
      try {
        if (failure) throw failure;
        const tls = handle._ctx.tlsServers?.get(this);
        info = host.tcpListen(hostname, port, backlog, ipv6Only, !!pipe, pipe?.mode,
          clusterToken, handle._ctx.sharedListeners?.has(this), !!tls, tls?.cert, tls?.key, tls?.alpn, reusePort, opts.fd);
      } catch (err) {
        return listenError(this, err, opts);
      }
      return this._bound(info, pipe?.path, opts.fd === undefined ? port : info.port);
    }
    _bound(info, path, port) {
      bindHandle(this, info.id);
      this._handle = {close:cb => this.close(cb)};
      serverHandles.set(this._handle,this);
      this.listening = true;
      this._closing = false;
      this._address = path || (info.address === undefined ? null : local(info));
      if (serverListen.asyncEnd.hasSubscribers) serverListen.asyncEnd.publish({server:this});
      this._connectionKey = path ? "-1:" + path + ":-1" :
        this._address && this._address.family.slice(-1) + ":" + info.address + ":" + port;
      proc.nextTick(() => { if (this.listening && info.id === this._id) this.emit("listening"); });
      return this;
    }
    close(cb) {
      const active = this.listening;
      stopListening(this);
      if (typeof cb === "function") {
        this.once("close", () => {
          if (active) cb.call(this);
          else cb.call(this, error("ERR_SERVER_NOT_RUNNING", "Server is not running."));
        });
      }
      this.listening = false;
      this._closing = true;
      this._handle = null;
      for (const peer of this._workers?.slice() ?? []) peer.close();
      if (typeof this._address !== "string") this._address = null;
      if (this._id) host.tcpClose(this._id, false);
      else this._maybeClose();
      return this;
    }
    _maybeClose() {
      if (this._closing && !this._id && !this._connections && !this._workers?.length) {
        this._closing = false;
        proc.nextTick(() => this.emit("close"));
      }
    }
    _accept(info) {
      if (info.remoteAddress && this.blockList?.check(info.remoteAddress, family(info.remoteAddress))) {
        host.tcpClose(info.id, false);
        return;
      }
      if (!this.listening || this._connections >= this.maxConnections) {
        host.tcpClose(info.id, false);
        this.emit("drop", {localAddress:info.address, localPort:info.port,
          localFamily:family(info.address),remoteAddress:info.remoteAddress,
          remotePort:info.remotePort, remoteFamily:family(info.remoteAddress)});
        return;
      }
      const socket = new Socket({ ...this._opts, allowHalfOpen:this.allowHalfOpen });
      socket.server = this;
      this._connections++;
      bindHandle(socket, info.id);
      if (this.pauseOnConnect) socket.pause();
      socket._open(info, true);
      this.emit("connection", socket);
      socket._pull();
      if (serverSocket.hasSubscribers) serverSocket.publish({socket});
    }
    _disconnected() {
      this._connections--;
      handle._ctx.clusterServers?.get(this)?.capacity(false);
      this._maybeClose();
    }
  }

  // @ref LLP 0019.003#51-duplex-tcp — a function subclass passes its
  // own receiver. Keep the listener map and bind callbacks to that object.
  function Socket(opts) {
    if (!new.target && this instanceof Socket) {
      Duplex.call(this);
      SocketImpl.initialize.call(this, opts);
      return;
    }
    return Reflect.construct(SocketImpl, [opts], new.target || Socket);
  }
  function Server(opts, fn) {
    if (!new.target && this instanceof Server) {
      EventEmitter.call(this);
      ServerImpl.initialize.call(this, opts, fn);
      return;
    }
    return Reflect.construct(ServerImpl, [opts, fn], new.target || Server);
  }
  Socket.prototype = SocketImpl.prototype;
  Object.defineProperty(Socket.prototype,"addListener",Object.getOwnPropertyDescriptor(Socket.prototype,"on"));
  Server.prototype = ServerImpl.prototype;
  Object.defineProperty(Socket.prototype, "constructor", {value: Socket});
  Object.defineProperty(Server.prototype, "constructor", {value: Server});
  function createServer(opts, fn) { return new Server(opts, fn); }
  function connect(...args) {
    const opts = typeof args[0] === "object" ? args[0] : {};
    return new Socket(opts).connect(...args);
  }
  Object.assign(net, {Socket, Stream:Socket, Server, createServer, connect, createConnection:connect});
  // @ref LLP 0019.003#44-child-processes — an exported socket no
  // longer services reads or holds a local server connection open.
  const serverHandles = new WeakMap();
  handle._ctx.netTransfer = {
    serverHandles,
    // @ref LLP 0019.003#45-worker-threads — only an attached, unused TCP
    // stream or listening TCP server may move. Never copy the JS wrappers.
    type(item) { return endpointTypes.get(item); },
    check(item) {
      const server = endpointTypes.get(item) === "Server";
      const live = item._handle && handles.get(item._id)?.target === item;
      const ctx = handle._ctx;
      if (live && (server ?
          item.listening && item._address?.address && !ctx.tlsServers?.has(item) &&
          !ctx.clusterServers?.has(item) && !ctx.sharedListeners?.has(item) :
          item.localAddress && item.remoteAddress && !item.encrypted && !tlsParents.has(item) &&
          !item.destroyed && !item.connecting && !item.bytesRead && !item.bytesWritten &&
          !item.readableLength && !item.writableLength && item.readableEncoding == null &&
          !item.writableEnded && !item._eof)) return item._id;
      throw error("ERR_WORKER_HANDLE_NOT_TRANSFERABLE", (server ? "net.Server" : "net.Socket") +
        " cannot be transferred in its current state; it must be a freshly created or accepted handle" +
        " that has not started reading and has no pending writes");
    },
    describe(item) {
      const {allowHalfOpen} = item;
      if (endpointTypes.get(item) === "Server") {
        const {address,port} = item._address;
        const {pauseOnConnect,noDelay,keepAlive,keepAliveInitialDelay,highWaterMark} = item;
        return {server:true,address,port,options:{allowHalfOpen,pauseOnConnect,noDelay,keepAlive,
          keepAliveInitialDelay:keepAliveInitialDelay * 1000,highWaterMark}};
      }
      return {server:false,address:item.localAddress,port:item.localPort,remoteAddress:item.remoteAddress,
        remotePort:item.remotePort,options:{allowHalfOpen}};
    },
    moved(item,localSlot) {
      const id = item._id;
      handles.delete(id);
      if (localSlot === -1) host.tcpClose(id,false);
      else if (localSlot !== undefined && !item._refed) host.tcpRef(id,true);
      item._id = 0;
      item._handle = null;
      if (endpointTypes.get(item) === "Server") {
        stopListening(item,true);
        item.listening = false;
        item._address = null;
      } else {
        item._reading = false;
        movedSockets.add(item);
        item.destroy();
      }
    },
    detach(socket) {
      const id = socket._id;
      handles.delete(id);
      host.tcpClose(id,false);
      socket._id = 0;
      socket._handle = null;
      socket._reading = false;
      socket.setTimeout(0);
      const server = socket.server;
      socket.server = null;
      server?._disconnected(socket);
    },
    receive(info, listener, options) {
      if (listener) return new Server(options)._bound(info,info.path,info.port);
      const socket = new Socket(options);
      bindHandle(socket, info.id);
      socket._open(info,true);
      proc.nextTick(() => socket._pull());
      return socket;
    },
  };
  handle._ctx.SocketImpl = SocketImpl;
  handle._ctx.startTls = (socket, server) => {
    const wire = new Socket({allowHalfOpen:true}).unref();
    const [appId, wireId] = server ? host.tcpTlsPair(server._id) :
      host.tcpTlsPair(socket._tlsName, handle._ctx.tlsForSocket(socket), socket._alpn);
    bindHandle(socket, appId);
    bindHandle(wire, wireId);
    tlsParents.add(socket._parent);
    return wire;
  };
  handle._ctx.childPipe = id => {
    const socket = new Socket();
    bindHandle(socket, id);
    socket._pull();
    return socket;
  };
  // @ref LLP 0019.003#5-http-server — reuse the same socket after HTTP parsing stops.
  handle._ctx.bindUpgradedSocket = (socket, id, callback) => {
    socket._onUpgrade = callback;
    bindHandle(socket, id);
  };

  handle._ctx.netResources = visit => {
    for (const [id,{target}] of handles) {
      if (target._id !== id) continue;
      if (target instanceof Server)
        visit(typeof target._address === "string" ? "PipeWrap" : "TCPServerWrap",target._refed,target);
      else visit(target._path || typeof target.server?._address === "string" ? "PipeWrap" : "TCPSocketWrap",
        target._refed,target);
    }
  };
  handle.onTcp = handle._ctx.turn((id, kind, value) => handles.get(id)?.dispatch(kind,value));
  function deliver(target, id, kind, value) {
    if (kind === "close") {
      handles.delete(id);
      if (id !== target._id) return;
      if (target instanceof Server) {
        target._id = 0;
        target.listening = false;
        target._maybeClose();
      } else {
        const onClose = target._onHandleClose;
        target._onHandleClose = undefined;
        if (onClose) onClose();
        else target._closed();
      }
      return;
    }
    if (target instanceof Server) {
      if (kind === "accept") {
        target._accept(value);
        handle._ctx.clusterServers?.get(target)?.capacity(true);
      }
      else if (kind === "error") target.emit("error", value);
      return;
    }
    if (target.destroyed) return;
    switch (kind) {
      case "resolved": {
        const resolved = target._nativeLookup;
        target._nativeLookup = null;
        resolved(value);
        break;
      }
      case "connect": target._open(value, false); break;
      case "secure": target._secure(value); break;
      case "upgrade": {
        const callback = target._onUpgrade;
        target._onUpgrade = undefined;
        callback(value);
        target._pull();
        break;
      }
      // @ref LLP 0019.003#52-http-client — an idle HTTP socket owns no
      // parser. Discard input before the stream can buffer or emit it.
      case "data":
        if (idleSockets.has(target)) target.destroy();
        else target._receive(value);
        break;
      case "written": target._written(); break;
      case "end": target._receive(null); break;
      case "finish": target._finished(); break;
      case "error":
        if (value.syscall === "getaddrinfo") {
          value.hostname = target._host;
          target.emit("lookup", value, undefined, undefined, target._host);
        }
        else if (target.connecting && target._path) {
          value = pipeError(value, target._path);
        } else if (target._dial && value.syscall === "connect") {
          return target._attemptFailed(value);
        } else if (target.connecting) {
          value.address = target._host;
          value.port = target._port;
        }
        target.destroy(value);
    }
  }
}
