// @ref LLP 0019.003#52-http-client — stream HTTP/1 over the standalone net.Socket transport.
export function init(host, handle) {
  const {URL} = globalThis;
  const { modules, proc, Buffer, EventEmitter, SocketImpl, idleSockets } = handle._ctx;
  const net = modules["node:net"];
  const http = modules["node:http"];
  // @ref LLP 0019.003#52-http-client — replacing a global in an adapter
  // leaves the built-in module's original constructors intact.
  for (const key of ["WebSocket","MessageEvent","CloseEvent"]) {
    const value = globalThis[key];
    Object.defineProperty(http,key,{get:() => value,enumerable:true,configurable:true});
  }
  const {channel} = modules["node:diagnostics_channel"];
  const created = channel("http.client.request.created");
  const started = channel("http.client.request.start");
  const failed = channel("http.client.request.error");
  const finished = channel("http.client.response.finish");
  const { IncomingMessage, OutgoingMessage, validateHeaderName, validateHeaderValue } = http;
  const {headerList,headerPairs,uniqueHeaders} = handle._ctx.httpHeaders;
  const maxHeaderSize = 16384;
  const error = (code, message, Type = Error) => Object.assign(new Type(message), {code});
  const hangup = () => error("ECONNRESET", "socket hang up");
  const remove = (table, key, item) => {
    const list = table[key];
    if (!list) return;
    const index = list.indexOf(item);
    if (index >= 0) list.splice(index, 1);
    if (!list.length) delete table[key];
  };

  // Keep the HTTP path out of net.connect: its "path" option selects a local pipe.
  function connectOptions(options) {
    const opts = {...options, noDelay:options.noDelay ?? true};
    if (opts.socketPath != null) opts.path = opts.socketPath;
    else delete opts.path;
    delete opts.signal;
    return opts;
  }

  const queuedOptions = new WeakMap();
  // @ref LLP 0019.003#52-http-client — both public Agents can be
  // called as factories or used to initialize an inherited receiver.
  function agentConstructor(Impl) {
    function Agent(options) {
      if (!(this instanceof Agent)) return new Agent(options);
      Impl.initialize.call(this, options ?? {});
    }
    Object.setPrototypeOf(Agent, Object.getPrototypeOf(Impl));
    Agent.prototype = Impl.prototype;
    Object.defineProperty(Agent.prototype, "constructor", {value:Agent});
    return Agent;
  }
  class AgentImpl extends EventEmitter {
    static initialize(options) {
      EventEmitter.call(this);
      this.options = Object.assign(Object.create(null), options);
      this.options.noDelay ??= true;
      this.options.path = null;
      this.defaultPort = 80;
      this.protocol = "http:";
      this.requests = Object.create(null);
      this.sockets = Object.create(null);
      this.freeSockets = Object.create(null);
      this.keepAlive = !!options.keepAlive;
      this.keepAliveMsecs = options.keepAliveMsecs || 1000;
      const buffer = this.options.agentKeepAliveTimeoutBuffer;
      this.agentKeepAliveTimeoutBuffer = Number.isFinite(buffer) && buffer >= 0 ? buffer : 1000;
      this.maxSockets = options.maxSockets || Agent.defaultMaxSockets;
      this.maxTotalSockets = options.maxTotalSockets === undefined ? Infinity : options.maxTotalSockets;
      this.maxFreeSockets = options.maxFreeSockets || 256;
      this.totalSocketCount = 0;
      this._owners = new WeakMap();
      this.scheduling = options.scheduling || "lifo";
      if (!["lifo","fifo"].includes(this.scheduling))
        throw error("ERR_INVALID_ARG_VALUE", "The argument 'scheduling' must be one of: 'fifo', 'lifo'. Received " +
          modules["node:util"].inspect(this.scheduling), TypeError);
      if (typeof this.maxTotalSockets !== "number")
        throw handle._ctx.argumentTypeError("maxTotalSockets","number",this.maxTotalSockets);
      if (!(this.maxTotalSockets >= 1))
        throw error("ERR_OUT_OF_RANGE", 'The value of "maxTotalSockets" is out of range. It must be >= 1. Received ' +
          this.maxTotalSockets, RangeError);
      if (!(this.maxSockets >= 1))
        throw error("ERR_OUT_OF_RANGE", "Expected a positive socket limit", RangeError);
    }
    getName(opts = {}) {
      let name = (opts.host || "localhost") + ":" + (opts.port || "") + ":" + (opts.localAddress || "");
      if (opts.family === 4 || opts.family === 6) name += ":" + opts.family;
      if (opts.socketPath) name += ":" + opts.socketPath;
      return name;
    }
    createConnection(options, cb) { return net.createConnection(options); }
    createSocket(req, options, cb) {
      // @ref LLP 0019.003#52-http-client — count a socket only once the
      // connector supplies it. A custom agent may track pending work itself.
      const opts = connectOptions(options._agentKey === undefined ? {...options, ...this.options} : options);
      opts._agentKey = options._agentKey ?? this.getName(opts);
      if (this.keepAlive) {
        opts.keepAlive = true;
        opts.keepAliveInitialDelay = this.keepAliveMsecs;
      }
      let called = false;
      const done = (err, socket) => {
        if (called) return;
        called = true;
        if (!err) this._track(socket, opts);
        cb(err, socket);
      };
      try {
        const socket = this.createConnection(opts, done);
        if (socket) done(null, socket);
      } catch (err) {
        called = true;
        throw err;
      }
    }
    removeSocket(socket, options) {
      const key = options._agentKey ?? this.getName(options);
      remove(this.sockets, key, socket);
      if (socket.destroyed || !socket.writable) remove(this.freeSockets, key, socket);
      this._dispatch();
    }
    _capacity(key) {
      return this.totalSocketCount < this.maxTotalSockets && (this.sockets[key]?.length || 0) < this.maxSockets;
    }
    addRequest(req, options) {
      const opts = connectOptions({...options, ...this.options});
      const key = this.getName(opts);
      if (this instanceof HttpsAgent) {
        // Validate even on a pool hit. Queued connections must keep the
        // credentials that were in force when we selected the pool.
        const config = clientSettings(opts);
        if (typeof config === "object") opts.secureContext = config;
        else opts.ca = config;
      }
      req._pool = this;
      req._agentKey = opts._agentKey = key;
      const idle = this.freeSockets[key];
      while (idle?.length) {
        const socket = this.scheduling === "fifo" ? idle.shift() : idle.pop();
        if (!idle.length) delete this.freeSockets[key];
        this._detachIdle(socket);
        if (socket.destroyed || !socket.readable || !socket.writable) continue;
        this.reuseSocket(socket, req);
        (this.sockets[key] ||= []).push(socket);
        req.onSocket(socket);
        return;
      }
      if (!this._capacity(key)) {
        req._agentQueued = true;
        queuedOptions.set(req,opts);
        (this.requests[key] ||= []).push(req);
        if (this.totalSocketCount >= this.maxTotalSockets) {
          const spare = Object.keys(this.freeSockets)[0];
          if (spare) this.freeSockets[spare][0].destroy();
        }
        return;
      }
      this._create(req, opts, false);
    }
    _create(req, opts, replacement) {
      const key = opts._agentKey;
      this.sockets[key] ||= [];
      let assigned = false;
      const assign = (err, socket) => {
        if (assigned) return;
        assigned = true;
        if (err) {
          if (!this.sockets[key]?.length) delete this.sockets[key];
          req.onSocket(null, err);
          this._dispatch();
          return;
        }
        if (!this._owners.has(socket)) this._track(socket, opts);
        req.onSocket(socket);
        if (replacement) socket.emit("free");
      };
      try {
        this.createSocket(req, opts, assign);
      } catch (err) {
        if (!assigned) {
          assigned = true;
          if (!this.sockets[key]?.length) delete this.sockets[key];
          if (replacement) { req.onSocket(null, err); return; }
        }
        throw err;
      }
    }
    _track(socket, opts) {
      this.totalSocketCount++;
      (this.sockets[opts._agentKey] ||= []).push(socket);
      const onTimeout = () => { if (idleSockets.has(socket)) socket.destroy(); };
      // @ref LLP 0019.003#52-http-client — a connector can subscribe
      // before the pool. It still sees the completed request. Listeners
      // registered by a request see the pool's decision instead.
      const onFree = () => {
        const owner = this._owners.get(socket);
        if (!owner) return;
        const req = owner.releasing;
        if (req) {
          owner.releasing = null;
          this._returnSocket(req, socket, owner);
        }
        this.emit("free", socket, opts);
      };
      const detach = () => {
        if (!this._owners.delete(socket)) return;
        socket.off("close", detach).off("agentRemove", detach).off("timeout", onTimeout).off("free", onFree);
        this._detachIdle(socket);
        remove(this.freeSockets, opts._agentKey, socket);
        this.totalSocketCount--;
        this.removeSocket(socket, opts);
      };
      this._owners.set(socket, {opts,detach});
      socket.on("close", detach).on("agentRemove", detach).on("timeout", onTimeout).on("free", onFree);
    }
    _shift(key) {
      const list = this.requests[key];
      // @ref LLP 0019.003#52-http-client — cancellation remains visible
      // in agent.requests until a socket is available. Skip those entries
      // without assigning them the socket or sending any of their bytes.
      while (list.length) {
        const req = list.shift();
        if (!list.length) delete this.requests[key];
        req._agentQueued = false;
        const opts = queuedOptions.get(req);
        queuedOptions.delete(req);
        if (!req.destroyed) return {req,opts};
        if (req._queuedClose) {
          proc.nextTick(req._queuedClose);
          req._queuedClose = undefined;
        }
      }
    }
    _dispatch() {
      if (this._dispatching) return;
      this._dispatching = true;
      try {
        for (const key of Object.keys(this.requests)) {
          while (this.requests[key] && this._capacity(key)) {
            const next = this._shift(key);
            if (!next) break;
            this._create(next.req, next.opts, true);
          }
        }
      } finally { this._dispatching = false; }
    }
    _detachIdle(socket) {
      const close = idleSockets.get(socket);
      if (!close) return;
      idleSockets.delete(socket);
      socket.off("readable", close).off("end", close).off("error", close);
    }
    keepSocketAlive(socket) {
      socket.setKeepAlive(true, this.keepAliveMsecs);
      socket.unref();
      // @ref LLP 0019.003#52-http-client — expire idle sockets before the server's deadline.
      const timeout = this.options.timeout || 0;
      const hint = /^timeout=(\d+)/.exec(socket._httpMessage?.res?.headers?.["keep-alive"]);
      const remaining = hint ? Number(hint[1]) * 1000 - this.agentKeepAliveTimeoutBuffer : Infinity;
      socket.setTimeout(remaining > 0 ? Math.min(timeout, remaining) : timeout);
      return remaining > 0;
    }
    reuseSocket(socket, req) {
      socket.ref();
      req.reusedSocket = true;
    }
    _release(req, socket) {
      const owner = this._owners.get(socket);
      if (!owner) return; // The application took ownership with agentRemove.
      if (!req.shouldKeepAlive) return this._returnSocket(req, socket, owner);
      owner.releasing = req;
      socket.emit("free");
    }
    _returnSocket(req, socket, owner) {
      const {opts} = owner;
      const key = opts._agentKey;
      const reusable = !socket.destroyed && socket.readable && !socket.readableLength &&
        socket.writable && !socket.writableLength && req.shouldKeepAlive;
      // Hand an active connection straight to the next waiter. Only a
      // socket retrieved from the idle pool counts as reused in Node.
      const next = reusable && this.requests[key] && this._shift(key);
      if (next) {
        socket._httpMessage = next.req;
        next.req.onSocket(socket);
        return;
      }
      const needSlot = this.totalSocketCount >= this.maxTotalSockets &&
        Object.keys(this.requests).length > 0;
      // Several async connectors can finish together. Retire surplus
      // connections before considering the next socket for the idle pool.
      const idle = this.freeSockets[key]?.length || 0;
      const excess = this.totalSocketCount > this.maxTotalSockets ||
        (this.sockets[key]?.length || 0) + idle > this.maxSockets;
      const keep = reusable && !needSlot && !excess && this.keepAlive &&
        idle < this.maxFreeSockets && this.keepSocketAlive(socket);
      socket._httpMessage = null;
      if (!keep) {
        socket.destroy();
      } else {
        // @ref LLP 0019.003#52-http-client — only custom streams need
        // a listener. Native TCP and TLS check before emitting input.
        const close = () => socket.destroy();
        idleSockets.set(socket, close);
        if (!(socket instanceof SocketImpl)) socket.on("readable", close).on("end", close);
        socket.once("error", close);
        (this.freeSockets[key] ||= []).push(socket);
        this.removeSocket(socket, opts);
        socket.resume();
      }
      if (excess) owner.detach();
    }
    destroy() {
      for (const table of [this.freeSockets, this.sockets])
        for (const list of Object.values(table)) for (const socket of list) socket.destroy();
    }
  }
  const Agent = agentConstructor(AgentImpl);
  Agent.defaultMaxSockets = Infinity;

  function requestOptions(input, options) {
    const opts = Object.create(null);
    if (typeof input === "string") input = handle._ctx.parseURL(input);
    if (input instanceof URL) Object.assign(opts, modules["node:url"].urlToHttpOptions(input));
    else if (input != null) Object.assign(opts, input);
    if (options != null) Object.assign(opts, options);
    return opts;
  }

  function validateTimeout(ms) {
    if (typeof ms !== "number")
      throw error("ERR_INVALID_ARG_TYPE", 'The "timeout" argument must be of type number', TypeError);
    if (!Number.isFinite(ms) || ms < 0)
      throw error("ERR_OUT_OF_RANGE", "Invalid timeout", RangeError);
  }
  function bodyBytes(chunk, encoding) {
    if (typeof chunk === "string") return Buffer.from(chunk, encoding);
    if (chunk instanceof Uint8Array) return chunk;
    throw error("ERR_INVALID_ARG_TYPE", "Expected a string or Uint8Array", TypeError);
  }

  class ClientRequest extends OutgoingMessage {
    constructor(input, options, callback, defaults = http) {
      super();
      if (typeof options === "function") { callback = options; options = undefined; }
      const opts = this._options = requestOptions(input, options);
      this.agent = opts.agent === false ? new defaults.Agent() :
        opts.agent ?? (opts.createConnection ? undefined : defaults.globalAgent);
      if (this.agent != null && typeof this.agent.addRequest !== "function")
        throw handle._ctx.argumentTypeError("options.agent","one of Agent-like Object, undefined, or false",this.agent);
      const protocol = this.protocol = opts.protocol || defaults.globalAgent.protocol;
      // Multi-protocol agents may infer the protocol from a Node core
      // stack frame. Supply it explicitly when they support that query.
      const agentProtocol = this.agent?.protocol;
      const multi = defaults === https && protocol === "https:" && agentProtocol === "http:" &&
        typeof this.agent?.isSecureEndpoint === "function" &&
        this.agent.isSecureEndpoint({...opts, protocol}) === true;
      if (multi) opts.protocol = protocol;
      const expected = multi ? protocol : agentProtocol || defaults.globalAgent.protocol;
      if (protocol !== expected)
        throw error("ERR_INVALID_PROTOCOL", 'Protocol "' + protocol + '" not supported. Expected "' + expected + '"', TypeError);
      this.socketPath = opts.socketPath;
      if (opts.method != null && typeof opts.method !== "string") {
        const method = opts.method;
        const received = typeof method === "object" && method.constructor?.name ?
          "an instance of " + method.constructor.name : typeof method === "function" ?
          "function " + method.name : "type " + typeof method + " (" + modules["node:util"].inspect(method) + ")";
        throw error("ERR_INVALID_ARG_TYPE", 'The "options.method" property must be of type string. Received ' + received, TypeError);
      }
      validateHeaderName(opts.method || "GET", "Method");
      this.method = (opts.method || "GET").toUpperCase();
      this.path = String(opts.path || "/");
      if (/[^\x21-\xff]/.test(this.path))
        throw error("ERR_UNESCAPED_CHARACTERS", "Request path contains unescaped characters", TypeError);
      const hostname = this.host = opts.host = opts.hostname || opts.host || "localhost";
      if (typeof hostname !== "string") throw error("ERR_INVALID_ARG_TYPE", "Invalid hostname", TypeError);
      // A custom connector without an Agent has no implicit port to
      // omit from Host. The fallback for the connection itself is 80.
      const defaultPort = opts.defaultPort || (multi ? defaults.globalAgent.defaultPort : this.agent?.defaultPort);
      const port = opts.port = opts.port || defaultPort || 80;
      if (opts.timeout !== undefined) validateTimeout(opts.timeout);
      if (opts.maxHeaderSize !== undefined && (!Number.isInteger(opts.maxHeaderSize) || opts.maxHeaderSize < 0))
        throw error("ERR_OUT_OF_RANGE", "Invalid maximum header size", RangeError);
      this.maxHeaderSize = opts.maxHeaderSize || maxHeaderSize;
      this.maxHeadersCount = null;
      this.reusedSocket = this.aborted = false;
      this.socket = this.res = this.timeoutCb = null;
      this.shouldKeepAlive = !!this.agent && (this.agent.keepAlive || Number.isFinite(this.agent.maxSockets));
      this.writableHighWaterMark = opts.highWaterMark ?? 65536;
      this.writableCorked = this.writableLength = this._pending = 0;
      this.outputData = this._queue;
      this._bodyDefault = !["GET","HEAD","DELETE","OPTIONS","TRACE","CONNECT"].includes(this.method);
      this._uniqueHeaders = uniqueHeaders(opts.uniqueHeaders);
      if (opts.joinDuplicateHeaders !== undefined && typeof opts.joinDuplicateHeaders !== "boolean")
        throw handle._ctx.argumentTypeError("options.joinDuplicateHeaders","boolean",opts.joinDuplicateHeaders);
      if (Array.isArray(opts.headers)) {
        this._rawFields = headerPairs(headerList(opts.headers),this._uniqueHeaders);
      } else if (opts.headers) {
        for (const key of Object.keys(opts.headers)) this.setHeader(key,opts.headers[key]);
      }
      const authorityHeader = this.getHeader("host");
      if (this.agent && authorityHeader && typeof authorityHeader !== "string")
        throw handle._ctx.argumentTypeError("options.headers.host","string",authorityHeader);
      const setHost = opts.setHost ?? (opts.setDefaultHeaders !== false);
      if (!this._rawFields && !authorityHeader && setHost) {
        let authority = hostname.includes(":") && !hostname.startsWith("[") ? "[" + hostname + "]" : hostname;
        if (+port !== +defaultPort) authority += ":" + port;
        this.setHeader("Host", this.method === "CONNECT" ? this.path : authority);
      }
      if (opts.auth && !Array.isArray(opts.headers) && !this.hasHeader("authorization"))
        this.setHeader("Authorization", "Basic " + Buffer.from(opts.auth).toString("base64"));
      if (callback) this.once("response", callback);
      // The agent may assign a pooled socket in an unrelated request's context.
      this.onSocket = handle._ctx.bindContext(this.onSocket);
      if (created.hasSubscribers) created.publish({request:this});
      if (opts.signal) {
        const abort = () => {
          const err = error("ABORT_ERR", "The operation was aborted");
          err.name = "AbortError";
          err.cause = opts.signal.reason;
          this.destroy(err);
        };
        if (opts.signal.aborted) { abort(); return; }
        opts.signal.addEventListener("abort", abort, {once:true});
        this.once("close", () => opts.signal.removeEventListener("abort", abort));
      }
      if (this.hasHeader("expect") || Array.isArray(opts.headers)) {
        // With no Agent this head is serialized before the custom
        // connector disables pooling. Only a delimited request can
        // advertise keep-alive during that early flush.
        if (!this.agent)
          this.shouldKeepAlive = this._bodyDefault || this.hasHeader("content-length") ||
            !!this._rawFields?.some(([name]) => name.toLowerCase() === "content-length");
        this.flushHeaders();
      }
      if (this.agent) this.agent.addRequest(this, opts);
      else {
        this.shouldKeepAlive = false;
        let called = false;
        const assign = (err, socket) => {
          if (called) return;
          called = true;
          this.onSocket(socket, err);
        };
        const socket = opts.createConnection(connectOptions(opts), assign);
        if (socket) assign(null, socket);
      }
    }
    onSocket(socket, err) {
      if (err) { proc.nextTick(() => this.destroy(err)); return; }
      if (this.destroyed) { socket.destroy(); return; }
      this._assigned = socket;
      const bind = handle._ctx.bindContext;
      this._onError = bind(err => {
        if (this._cancelPending) this._finishCancel(err);
        else this._fail(err);
      });
      socket.on("error", this._onError);
      proc.nextTick(() => {
        if (this._cancelPending) {
          // A custom connector may have queued its own failure first.
          if (!socket._hadError || socket._writeErrorEmitted) this._finishCancel();
          return;
        }
        if (this.destroyed) return;
        this.socket = socket;
        socket._httpMessage = this;
        socket.parser = this._parser = new ResponseParser(this);
        this._data = bind(data => this._parser.receive(data));
        this._end = bind(() => {
          this.shouldKeepAlive = false;
          this._parser.eof();
        });
        this._closed = bind(() => {
          if (this.destroyed) return;
          if (!this.res?.complete) this._fail(hangup());
          else if (!this.writableFinished) this.destroy();
        });
        socket.on("data", this._data).on("end", this._end).on("close", this._closed);
        const timeout = this._options.timeout ?? this.agent?.options?.timeout ?? 0;
        socket.setTimeout?.(timeout);
        if (this._options.timeout !== undefined || this.agent?.options?.timeout) this._listenTimeout();
        if (this._timeoutMs !== undefined) this._applyTimeout();
        if (this._noDelay !== undefined) socket.setNoDelay(this._noDelay);
        if (this._keepAlive) socket.setKeepAlive(...this._keepAlive);
        this.emit("socket", socket);
        if (started.hasSubscribers) started.publish({request:this});
        this._flush();
      });
    }
    _detach(releasing = false) {
      const socket = this._assigned;
      if (!socket) return;
      if (!releasing && socket._httpMessage === this) socket._httpMessage = null;
      socket.off("error", this._onError);
      if (this.socket) {
        socket.parser = null;
        socket.off("end", this._end).off("close", this._closed);
        // @ref LLP 0019.003#52-http-client — on an interrupted response
        // the parser is still attached when observers receive close.
        if (this.destroyed && this.res && !this.res.complete && !this.res.closed) {
          this.res.once("close", () => proc.nextTick(() => socket.off("data", this._data)));
        } else socket.off("data", this._data);
      }
      if (this._onConnectTimeout) socket.off("connect", this._onConnectTimeout);
      if (this.timeoutCb) socket.off("timeout", this.timeoutCb);
      if (this._responseTimeout) socket.off("timeout", this._responseTimeout);
      this.timeoutCb = this._responseTimeout = null;
    }
    _listenTimeout() {
      if (this.timeoutCb) return;
      this.timeoutCb = handle._ctx.bindContext(() => this.emit("timeout"));
      this.socket.once("timeout", this.timeoutCb);
    }
    setTimeout(ms, cb) {
      if (this.destroyed) return this;
      validateTimeout(ms);
      if (cb) this.once("timeout", cb);
      this._timeoutMs = ms;
      if (this.socket) this._applyTimeout();
      return this;
    }
    _applyTimeout() {
      this._listenTimeout();
      const socket = this.socket;
      if (socket.connecting) {
        if (!this._onConnectTimeout) {
          this._onConnectTimeout = () => socket.setTimeout(this._timeoutMs);
          socket.once("connect", this._onConnectTimeout);
        }
      }
      else socket.setTimeout(this._timeoutMs);
    }
    setNoDelay(noDelay = true) {
      this._noDelay = noDelay;
      this.socket?.setNoDelay(noDelay);
      return this;
    }
    setSocketKeepAlive(enable = false, delay = 0) {
      this._keepAlive = [enable, delay];
      this.socket?.setKeepAlive(enable, delay);
      return this;
    }
    _implicitHeader() { this._sendHead(); }
    _sendHead(length, more = false) {
      if (this.headersSent) return;
      // @ref LLP 0019.003#52-http-client — automatic wire fields do
      // not change the public collection returned by getHeaders().
      const pairs = this._rawFields || this._headerPairs(this._uniqueHeaders);
      const fields = Object.create(null);
      for (const [name,value] of pairs) fields[name.toLowerCase()] = value;
      const automatic = this._options.setDefaultHeaders !== false;
      if (automatic && fields.connection === undefined && !this._removedConnection)
        pairs.push(["Connection", this.shouldKeepAlive ? "keep-alive" : "close"]);
      if (/\bclose\b/i.test(fields.connection)) this.shouldKeepAlive = false;
      let sized = fields["content-length"] !== undefined;
      let transfer = fields["transfer-encoding"];
      if (automatic && this._bodyDefault && !sized && transfer === undefined) {
        if (length !== undefined && !this._trailerPairs?.length) {
          pairs.push(["Content-Length", String(length)]);
          sized = true;
        } else {
          transfer = "chunked";
          pairs.push(["Transfer-Encoding", transfer]);
        }
      }
      this.chunkedEncoding = /\bchunked\b/i.test(transfer);
      if (sized) this._contentLength = Number(fields["content-length"] ?? length);
      // Bytes after a CONNECT head belong to the tunnel, even without a length.
      this._hasBody = this.method === "CONNECT" || this.chunkedEncoding || sized;
      if (transfer !== undefined && sized)
        throw error("ERR_HTTP_CONTENT_LENGTH_MISMATCH", "Conflicting request body framing");
      let wire = this.method + " " + this.path + " HTTP/1.1\r\n";
      for (const [name,value] of pairs) wire += name + ": " + value + "\r\n";
      this.headersSent = true;
      // @ref LLP 0019.003#52-http-client — the first write and its
      // implicit head share a flush, including on an assigned socket.
      this._enqueue(Buffer.from(wire + "\r\n", "latin1"), undefined, more);
    }
    flushHeaders() { if (!this.destroyed) this._sendHead(); }
    cork() { this.writableCorked++; }
    uncork() { if (this.writableCorked) this.writableCorked--; this._flush(); }
    _enqueue(data, cb, more = false) {
      this.writableLength += data.length;
      this._pending++;
      this.outputSize += data.length;
      this._queue.push({data, cb});
      if (!more) this._flush();
    }
    _flush() {
      if (!this.socket || this.writableCorked || this.destroyed) return;
      while (this._queue.length && !this.destroyed) {
        // @ref LLP 0019.003#52-http-client — coalesce small frames queued
        // before socket assignment. Preserve chunk framing and callback
        // order without waiting on one host round trip per tiny write.
        let count = 1, size = this._queue[0].data.length;
        while (count < this._queue.length && size + this._queue[count].data.length <= 65536)
          size += this._queue[count++].data.length;
        const batch = this._queue.splice(0,count);
        this.outputSize -= size;
        const data = count === 1 ? batch[0].data : Buffer.concat(batch.map(item => item.data),size);
        this.socket.write(data, err => {
          this.writableLength -= data.length;
          this._pending -= count;
          if (err) this._writeFailure ??= err;
          for (const {cb} of batch) if (cb) cb(err);
          if (this.destroyed) return;
          // Socket.destroy(err) fails pending writes first and then emits error.
          // Keep our socket error handler installed through that emission.
          if (err) { if (!this.socket.destroyed) this._fail(err); return; }
          if (!this._pending && this.writableNeedDrain && !this.writableEnded) {
            this.writableNeedDrain = false;
            this.emit("drain");
          }
          this._finish();
        });
      }
      this._finish();
    }
    write(chunk, encoding, callback) {
      if (typeof encoding === "function") { callback = encoding; encoding = undefined; }
      if (this.writableEnded || this.destroyed) {
        const err = error("ERR_STREAM_WRITE_AFTER_END", "write after end");
        proc.nextTick(() => { if (callback) callback(err); if (!this.destroyed) this.destroy(err); });
        return false;
      }
      const data = bodyBytes(chunk, encoding);
      if (this.strictContentLength) this._countBody(data.length, false);
      this._sendHead(undefined, data.length > 0);
      return this._writeBody(data, callback);
    }
    _writeBody(data, callback) {
      if (!data.length) {
        if (callback) proc.nextTick(callback);
        return true;
      }
      // @ref LLP 0019.003#52-http-client — an explicit write still
      // reaches the connector when this method has no automatic framing.
      // Never offer a connection with unframed output back to the pool.
      if (!this._hasBody) this.shouldKeepAlive = false;
      if (this.chunkedEncoding) {
        this._enqueue(Buffer.concat([Buffer.from(data.length.toString(16) + "\r\n"), data, Buffer.from("\r\n")]), callback);
      } else this._enqueue(data, callback);
      if (this.writableLength >= this.writableHighWaterMark) this.writableNeedDrain = true;
      return !this.writableNeedDrain;
    }
    end(chunk, encoding, callback) {
      if (typeof chunk === "function") { callback = chunk; chunk = null; }
      if (typeof encoding === "function") { callback = encoding; encoding = undefined; }
      if (this._writeFailure) {
        if (callback) proc.nextTick(callback, this._writeFailure);
        return this;
      }
      if (this.destroyed || this.writableEnded) return this;
      const data = chunk == null ? null : bodyBytes(chunk, encoding);
      if (this.strictContentLength && data) this._countBody(data.length, true);
      if (callback) this._endCallbacks.push(callback);
      this._sendHead(data?.length || 0, !!data?.length);
      if (data) this._writeBody(data);
      if (this.strictContentLength) this._countBody(0, true);
      if (this.chunkedEncoding) this._enqueue(Buffer.from("0\r\n" + this._trailerBlock() + "\r\n", "latin1"));
      this.writableEnded = true;
      this.writableCorked = 0;
      this._flush();
      return this;
    }
    _finish() {
      if (this.destroyed || this._writeFailure || this._pending || !this.writableEnded || this.writableFinished) return;
      this._emitFinish();
      this._maybeRelease();
    }
    _maybeRelease() {
      if (!this.res?.readableEnded || this.destroyed) return;
      // Release a producer still waiting to finish an unframed request.
      if (!this.writableFinished) {
        if (!this._hasBody && !this.writableEnded) this.destroy();
        return;
      }
      // @ref LLP 0019.003#52-http-client — give up the socket before user
      // end listeners run, and notify the agent on the next tick.
      const pool = this._pool;
      const release = () => {
        this._close();
        if (pool) pool._release(this, this.socket);
        else if (this.shouldKeepAlive) this.socket.emit("free");
        else if (this.socket.destroySoon) this.socket.destroySoon();
        else this.socket.end();
      };
      if (this.shouldKeepAlive) {
        this.destroyed = true;
        this._detach(!!pool);
        this.res.socket = null;
        proc.nextTick(release);
      } else {
        proc.nextTick(() => {
          if (this.destroyed) return;
          this.destroyed = true;
          this._detach();
          release();
        });
      }
    }
    _close() {
      if (this.closed) return;
      this.closed = true;
      this.emit("close");
    }
    abort() {
      if (this.aborted || this.destroyed) return;
      this.aborted = true;
      proc.nextTick(() => this.emit("abort"));
      this.destroy();
    }
    _fail(err) {
      if (this.destroyed) return;
      if (this.res && !this.res.complete) {
        this.res.destroy(err, true);
        return;
      }
      this.destroy(err);
    }
    _finishCancel(socketError) {
      this._cancelPending = false;
      this._detach();
      const socket = this._assigned;
      if (this._pool && !socketError) this._pool._release(this, socket);
      else socket.destroy();
      this._notifyDestroyed(this._cancelError || socketError);
    }
    _notifyDestroyed(err) {
      if (!err && !this.aborted && !this.res) err = hangup();
      this.outputSize = 0;
      for (const item of this._queue.splice(0)) if (item.cb) item.cb(err || hangup());
      if (this._writeFailure)
        for (const cb of this._endCallbacks.splice(0)) cb.call(this,this._writeFailure);
      if (err) {
        if (failed.hasSubscribers) failed.publish({request:this,error:err});
        this.emit("error", err);
      }
      this._close();
    }
    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      if (this._agentQueued) {
        this._queuedClose = handle._ctx.bindContext(() => this._notifyDestroyed(err));
        return this;
      }
      // Nothing has been sent until the socket event. Let onSocket return
      // an untouched connection to its pool even if it is still connecting.
      if (this._assigned && !this.socket) {
        this._cancelPending = true;
        this._cancelError = err;
        return this;
      }
      this._detach();
      this._assigned?.destroy();
      proc.nextTick(() => this._notifyDestroyed(err));
      // @ref LLP 0019.003#52-http-client — the request owns the caller's
      // error. A reader of the interrupted response sees a reset.
      if (this.res && !this.res.destroyed)
        this.res.destroy(this.res.complete ? undefined : error("ECONNRESET","aborted"), true);
      return this;
    }
  }

  // Consume a socket incrementally. Keep only incomplete framing and any unread
  // suffix of the current socket chunk when IncomingMessage signals backpressure.
  // @ref LLP 0019.003#52-http-client — use identical head and body framing
  // for ClientRequest and the callback parser used by socket interceptors.
  class WireParser {
    fields(trailers, limit, request) {
      let fields;
      try { fields = host.httpParseHead(this.buffer, trailers, limit, request, request ? this.headerCount : 0); }
      catch (err) {
        if (err.code === "HPE_HEADER_OVERFLOW")
          err.rawPacket = Buffer.from(this.buffer.subarray(0,32768));
        this.fail(err);
        return;
      }
      if (!fields) return;
      this.buffer = this.buffer.subarray(+fields[0]);
      return fields;
    }
    frame(fields, request, noBody) {
      // Framing is independent of the number of fields exposed to the user.
      let length, transfer = "", connection = "", upgrade = false;
      for (let i = 4; i < fields.length; i += 2) {
        const value = fields[i + 1];
        switch (fields[i].toLowerCase()) {
          case "content-length": length = Number(value); break;
          case "transfer-encoding": transfer += "," + value; break;
          case "connection": connection += "," + value; break;
          case "upgrade": upgrade = !!value; break;
        }
      }
      this.upgrade = (request && fields[2] === "CONNECT") ||
        (upgrade && /\bupgrade\b/i.test(connection) && (request || +fields[2] === 101));
      this.keepAlive = !/\bclose\b/i.test(connection) &&
        (fields[1] === "1.1" || /\bkeep-alive\b/i.test(connection));
      if (noBody) {
        this.remaining = 0;
        this.state = "fixed";
      } else if (/,\s*chunked\s*$/i.test(transfer)) {
        this.state = "size";
      } else if (request && transfer) {
        this.fail(error("HPE_INVALID_TRANSFER_ENCODING", "Parse Error: Invalid Transfer-Encoding"));
        return false;
      } else if (request || length !== undefined) {
        if (length !== undefined && !Number.isSafeInteger(length)) {
          this.fail(error("HPE_INVALID_CONTENT_LENGTH", "Parse Error: Invalid content length"));
          return false;
        }
        this.state = "fixed";
        this.remaining = length ?? 0;
      } else {
        this.state = "until-close";
        this.keepAlive = false;
      }
      return true;
    }
    pump() {
      this.blocked = false;
      while (this.buffer?.length && this.state !== "done" && !this.stopped()) {
        const buf = this.buffer;
        if (this.state === "head" || this.state === "trailers") {
          if (!this.head(this.state === "trailers")) return;
          continue;
        }
        if (this.state === "size") {
          const pos = buf.indexOf(10);
          if (pos < 0 && buf.length < maxHeaderSize) return;
          if (pos < 2 || pos >= maxHeaderSize || buf[pos - 1] !== 13)
            return this.fail(error("HPE_INVALID_CHUNK_SIZE", "Parse Error: Invalid chunk size"));
          const digits = buf.subarray(0, pos - 1).toString("latin1").split(";", 1)[0].trim();
          const n = parseInt(digits, 16);
          if (!/^[0-9a-f]+$/i.test(digits) || !Number.isSafeInteger(n))
            return this.fail(error("HPE_INVALID_CHUNK_SIZE", "Parse Error: Invalid chunk size"));
          this.buffer = buf.subarray(pos + 1);
          this.remaining = n;
          this.state = n ? "chunk" : "trailers";
          continue;
        }
        if (this.state === "boundary") {
          if (buf.length < 2) return;
          if (buf[0] !== 13 || buf[1] !== 10)
            return this.fail(error("HPE_CR_EXPECTED", "Parse Error: Invalid chunk ending"));
          this.buffer = buf.subarray(2);
          this.state = "size";
          continue;
        }
        const size = this.state === "until-close" ? buf.length : Math.min(buf.length, this.remaining);
        this.buffer = buf.subarray(size);
        const canRead = this.body(buf.subarray(0, size));
        if (this.state !== "until-close") {
          this.remaining -= size;
          if (!this.remaining) {
            if (this.state === "fixed") { this.complete(); continue; }
            this.state = "boundary";
          }
        }
        if (!canRead) {
          this.blocked = true;
          this.pauseBody();
          return;
        }
      }
    }
  }

  class ResponseParser extends WireParser {
    constructor(req) {
      super();
      this.req = req;
      this.headerCount = handle._ctx.httpHeaders.headerCount(req);
      this.state = "head";
      this.buffer = null;
    }
    receive(data) {
      if (this.state === "done") {
        this.req.shouldKeepAlive = false;
        return;
      }
      this.buffer = this.buffer?.length ? Buffer.concat([this.buffer, data]) : data;
      this.pump();
    }
    eof() {
      if (this.state === "done") return;
      if (this.state === "until-close") this.complete();
      else this.req._fail(this.req.res ? error("ECONNRESET", "aborted") : hangup());
    }
    complete() {
      this.state = "done";
      if (this.buffer?.length) this.req.shouldKeepAlive = false;
      this.buffer = null;
      this.req.res.complete = true;
      this.req.res.push(null);
    }
    pull() {
      if (this.state === "done" || this.req.destroyed) return;
      this.pump();
      if (!this.blocked && !this.req.destroyed) this.req.socket.resume();
    }
    fail(err) { this.req._fail(err); }
    stopped() { return this.req.destroyed; }
    pauseBody() { this.req.socket.pause(); }
    body(bytes) { return this.req.res.push(bytes); }
    head(trailers) {
      const req = this.req;
      const fields = this.fields(trailers,req.maxHeaderSize,false);
      if (!fields) return false;
      // @ref LLP 0019.003#52-http-client — Node passes up to 31 fields
      // directly. Larger heads and trailers go through a capped accumulator.
      const count = this.headerCount;
      const accumulate = trailers || fields.length >= 4 + 2 * 32;
      const raw = fields.slice(4, accumulate && count ? 4 + 2 * count : undefined);
      if (trailers) {
        req.res._addHeaderLines(raw, true);
        this.complete();
        return false;
      }
      const res = new IncomingMessage(req.socket);
      res.httpVersion = fields[1];
      res.httpVersionMajor = +res.httpVersion[0];
      res.httpVersionMinor = +res.httpVersion[2];
      res.statusCode = +fields[2];
      res.statusMessage = fields[3];
      res.joinDuplicateHeaders = !!req._options.joinDuplicateHeaders;
      res._addHeaderLines(raw, false, count);
      const status = res.statusCode;
      if (status < 200 && status !== 101) {
        if (status === 100) req.emit("continue");
        req.emit("information", {
          statusCode:status, statusMessage:res.statusMessage, httpVersion:res.httpVersion,
          httpVersionMajor:res.httpVersionMajor, httpVersionMinor:res.httpVersionMinor,
          headers:res.headers, rawHeaders:res.rawHeaders,
        });
        return true;
      }
      res.req = req;
      if (req.method === "CONNECT" || status === 101) {
        const name = req.method === "CONNECT" ? "connect" : "upgrade";
        req.res = res;
        res.upgrade = res.complete = true;
        this.state = "done";
        req._detach();
        req.destroyed = true;
        req.socket.emit("agentRemove");
        req.socket.readableFlowing = null;
        if (!req.emit(name, res, req.socket, this.buffer)) req.socket.destroy();
        this.buffer = null;
        req._close();
        return false;
      }
      res._onConsumed = () => {
        res._cancelBody = res._pullBody = undefined;
        req._maybeRelease();
      };
      res._cancelBody = () => req.destroy();
      res._pullBody = () => this.pull();

      if (!this.frame(fields,false,req.method === "HEAD" || status === 204 || status === 304))
        return false;
      if (!this.keepAlive) req.shouldKeepAlive = false;
      req.res = res;
      req._responseTimeout = handle._ctx.bindContext(() => res.emit("timeout"));
      req.socket.on("timeout", req._responseTimeout);
      if (finished.hasSubscribers) finished.publish({request:req,response:res});
      if (!req.emit("response", res)) res.resume();
      if (req.destroyed) return false;
      if (this.state === "fixed" && this.remaining === 0) {
        this.complete();
        return false;
      }
      return true;
    }
  }

  // @ref LLP 0019.003#5-http-server — application-owned Duplex streams
  // have no native listener. Use the same parser for their request bytes.
  handle._ctx.HttpWireParser = WireParser;
  // Keep interceptor classes and method tables out of worker startup.
  let common;
  Object.defineProperty(modules,"node:_http_common",{enumerable:true,get() {
    return common ??= httpCommon(WireParser,handle._ctx.httpHeaders,Buffer,error,maxHeaderSize);
  }});

  function request(input, options, callback) {
    return new ClientRequest(input, options, callback);
  }
  function get(input, options, callback) {
    return request(input, options, callback).end();
  }
  const agents = modules["node:_http_agent"] = {
    Agent,
    globalAgent: new Agent({keepAlive:true, scheduling:"lifo", timeout:5000}),
  };
  Object.assign(http, {request, get, ClientRequest, Agent, maxHeaderSize});
  Object.defineProperty(http, "globalAgent", {
    enumerable:true, configurable:true,
    get() { return agents.globalAgent; },
    set(agent) { agents.globalAgent = agent; }
  });

  // @ref LLP 0019.003#52-http-client — keep credentials out of socket
  // properties and agent pool keys. An explicit context owns an immutable
  // client configuration, independently of the original PEM buffers.
  const contexts = new WeakMap(), socketConfigs = new WeakMap();
  const release = new FinalizationRegistry(id => host.tlsContext(id));
  function pem(value, name) {
    if (typeof value === "string") return value;
    if (!ArrayBuffer.isView(value))
      throw handle._ctx.argumentTypeError("options." + name,"string or a buffer",value);
    return Buffer.from(value.buffer,value.byteOffset,value.byteLength).toString("utf8");
  }
  function bundle(value,name) {
    if (value == null) return undefined;
    return (Array.isArray(value) ? value : [value]).map(item=>pem(item,name)).join("\n");
  }
  function protocol(value,side) {
    if (value === "TLSv1.2") return 12;
    if (value === "TLSv1.3") return 13;
    throw error("ERR_TLS_INVALID_PROTOCOL_VERSION",'"' + value + '" is not a valid ' + side + ' TLS protocol version', TypeError);
  }
  function checkContextOptions(options) {
    for (const name of ["pfx","passphrase","secureProtocol","ciphers","sigalgs","crl","dhparam",
      "clientCertEngine","privateKeyEngine","privateKeyIdentifier","ecdhCurve","secureOptions"]) {
      if (options[name] != null && options[name] !== 0)
        throw error("ERR_NOT_IMPLEMENTED","Unsupported TLS context option " + name);
    }
  }
  function initialize(context,options) {
    checkContextOptions(options);
    const {ca,cert,key,minVersion="TLSv1.2",maxVersion="TLSv1.3"} = options;
    const min = protocol(minVersion,"minimum"), max = protocol(maxVersion,"maximum");
    if (min > max) throw error("ERR_TLS_INVALID_PROTOCOL_VERSION","Incompatible TLS version bounds");
    if ((cert == null) !== (key == null))
      throw error("ERR_INVALID_ARG_VALUE","TLS client authentication requires both cert and key");
    const chain = cert == null ? undefined : Buffer.from(bundle(cert,"cert"));
    let privateKey;
    if (key != null) {
      if (typeof key === "string") privateKey = Buffer.from(key);
      else if (ArrayBuffer.isView(key)) privateKey = Buffer.from(new Uint8Array(key.buffer,key.byteOffset,key.byteLength));
      else throw handle._ctx.argumentTypeError("options.key","string or a buffer",key);
    }
    let id;
    try { id = host.tlsContext(bundle(ca,"ca"),chain,privateKey,min === max ? min : 0); }
    finally { privateKey?.fill(0); }
    contexts.set(context,id);
    release.register(context,id);
    return context;
  }
  function SecureContext(secureProtocol,secureOptions,minVersion,maxVersion) {
    const context = new.target ? this : Object.create(SecureContext.prototype);
    return initialize(context,{secureProtocol,secureOptions,minVersion,maxVersion});
  }
  function createSecureContext(options = {}) {
    return initialize(Object.create(SecureContext.prototype),options);
  }
  function contextId(context) {
    const id = contexts.get(context);
    if (id === undefined) throw handle._ctx.argumentTypeError("options.secureContext","SecureContext",context);
    return id;
  }
  function clientSettings(opts, wrapping = false) {
    if (opts.rejectUnauthorized === false || opts.checkServerIdentity || (opts.socket && !wrapping) || opts.isServer)
      throw error("ERR_NOT_IMPLEMENTED", "Only verified TLS client connections are supported");
    if (opts.secureContext != null) {
      contextId(opts.secureContext);
      return opts.secureContext;
    }
    if (opts.cert != null || opts.key != null || opts.minVersion != null || opts.maxVersion != null)
      return createSecureContext(opts);
    checkContextOptions(opts);
    return bundle(opts.ca,"ca");
  }
  const nativeConfig = config => typeof config === "object" ? contextId(config) : config;
  handle._ctx.tlsForSocket = socket => nativeConfig(socketConfigs.get(socket));
  handle._ctx.tlsForSession = options => nativeConfig(clientSettings(options));
  // @ref LLP 0019.003#51-duplex-tcp — keep protocol IDs in their wire
  // format. A caller can reuse or mutate its view after construction.
  function convertALPNProtocols(protocols, out) {
    if (Array.isArray(protocols)) {
      const parts = [];
      for (const protocol of protocols) {
        const bytes = Buffer.from(protocol);
        if (bytes.length > 255)
          throw error("ERR_OUT_OF_RANGE", "ALPN protocol exceeds 255 bytes", RangeError);
        parts.push(Buffer.from([bytes.length]), bytes);
      }
      out.ALPNProtocols = Buffer.concat(parts);
    } else if (ArrayBuffer.isView(protocols)) {
      out.ALPNProtocols = Buffer.from(new Uint8Array(protocols.buffer,protocols.byteOffset,protocols.byteLength));
    }
  }
  function alpnList(protocols) {
    if (protocols == null) return;
    const out = {};
    convertALPNProtocols(protocols, out);
    const list = out.ALPNProtocols;
    if (!list || list.length > 65533)
      throw error("ERR_INVALID_ARG_VALUE", "Invalid ALPNProtocols", TypeError);
    for (let i = 0; i < list.length; i += 1 + list[i]) {
      if (!list[i] || i + list[i] >= list.length)
        throw error("ERR_INVALID_ARG_VALUE", "Invalid ALPN protocol length", TypeError);
    }
    return list;
  }
  const acceptedBy = Symbol();
  const tlsServers = handle._ctx.tlsServers = new WeakMap();
  class TLSSocket extends net.Socket {
    constructor(socket, opts = {}) {
      const server = opts[acceptedBy];
      const config = server ? undefined : clientSettings(opts, !!socket);
      if (socket && ["pipe","write","end","destroy","on","once","off"].some(k => typeof socket[k] !== "function"))
        throw handle._ctx.argumentTypeError("options.socket","Duplex",socket);
      super(opts);
      this.encrypted = true;
      this.secureConnecting = true;
      this.authorized = false;
      this.alpnProtocol = null;
      if (server) {
        this.server = server;
        this.servername = null;
      } else {
        this._tlsName = this.servername = String(opts.servername || opts.host || socket?._host || "localhost");
        socketConfigs.set(this,config);
        this._alpn = alpnList(opts.ALPNProtocols);
      }
      if (socket) this._wrap(socket, server);
    }
    getProtocol() { return this.destroyed ? null : this._version ?? null; }
    // @ref LLP 0019.003#51-duplex-tcp — expose the verified peer's
    // transmitted chain, independent of the local trust configuration.
    getPeerX509Certificate() {
      if (this.destroyed || !this._id || this.server) return;
      const der = host.tlsPeer(this._id,0);
      const X509 = modules["node:crypto"]?.X509Certificate;
      if (der && X509) return new X509(der);
    }
    getPeerCertificate(detailed = false) {
      if (this.destroyed || !this._id) return null;
      if (this.server) return {};
      const X509 = modules["node:crypto"]?.X509Certificate;
      let leaf, last;
      for (let i=0;;i++) {
        const der = host.tlsPeer(this._id,i);
        if (!der) break;
        const cert = X509 ? new X509(der).toLegacyObject() : {raw:Buffer.from(der)};
        if (!leaf) leaf = cert;
        else last.issuerCertificate = cert;
        if (!detailed) break;
        last = cert;
      }
      return leaf ?? {};
    }
    // @ref LLP 0019.003#52-http-client — tls.connect({socket}) consumes
    // the supplied stream, including unshifted input and queued writes.
    _wrap(parent, server) {
      this._parent = parent;
      if (server) this._copyEndpoints();
      this.connecting = true;
      const wire = handle._ctx.startTls(this, server);
      const fail = err => this.destroy(err);
      const eof = () => wire.end();
      parent.on("error", fail).once("close", eof);
      wire.on("error", fail);
      this.once("close", () => {
        const release = () => {
          parent.off("error", fail).off("close", eof).off("finish", release).off("close", release);
          wire.destroy();
          parent.destroy();
        };
        // A graceful TLS shutdown may still have ciphertext in flight.
        // Even if the agent discarded the inner connection, an HTTPS
        // proxy still needs its own close_notify before the TCP close.
        if (!parent.destroyed && !parent.writableFinished &&
            (this.writableFinished || parent.encrypted && !parent.connecting)) {
          parent.once("finish", release).once("close", release);
          // @ref LLP 0019.003#51-duplex-tcp — if the peer already sent
          // EOF and the listener closed, only this read can still deliver
          // the last ciphertext and trigger the transport's finish.
          if (this.writableFinished && this._refed) wire.ref();
          if (!this.writableFinished) {
            wire.destroy();
            parent.end();
          }
        } else release();
      });
      if (parent.destroyed) proc.nextTick(() => this.destroy(hangup()));
      else {
        try { parent.pipe(wire).pipe(parent); }
        catch (err) { this.destroy(); throw err; }
      }
    }
    _negotiated(info) {
      this.secureConnecting = false;
      this._version = info.version;
      this.alpnProtocol = info.alpn ? Buffer.from(info.alpn).toString("latin1") : false;
      if (this.server) this.servername = info.servername ?? false;
      else this.authorized = true;
    }
    _copyEndpoints() {
      for (const key of ["localAddress","localFamily","localPort","remoteAddress","remoteFamily","remotePort"])
        this[key] = this._parent[key];
    }
    _secure(info) {
      this._copyEndpoints();
      this.connecting = false;
      this._negotiated(info);
      this._options(this._noDelay, this._keepAlive);
      this._touch();
      this.emit(this.server ? "secure" : "secureConnect");
      this._flush();
      this._pull();
    }
    ref() { this._parent?.ref?.(); return super.ref(); }
    unref() { this._parent?.unref?.(); return super.unref(); }
    _options(delay, keepAlive) {
      if (!this._parent) return super._options(delay,keepAlive);
      if (delay) this._parent.setNoDelay?.(this._noDelay);
      if (keepAlive) this._parent.setKeepAlive?.(this._keepAlive, this._keepAliveDelay * 1000,
        this._keepAliveInterval === undefined ? undefined : this._keepAliveInterval * 1000,
        this._keepAliveCount);
    }
  }
  function connectTls(...args) {
    const cb = typeof args[args.length - 1] === "function" ? args.pop() : null;
    let opts;
    if (typeof args[0] === "object") opts = {...args[0]};
    else if (typeof args[0] === "string" && !(Number(args[0]) >= 0))
      opts = {...args[1], path:args[0]};
    else {
      const port = args.shift();
      const host = typeof args[0] === "string" ? args.shift() : undefined;
      opts = {...args[0], port};
      if (host) opts.host = host;
    }
    const socket = new TLSSocket(opts.socket, opts);
    if (cb) socket.once("secureConnect", cb);
    return opts.socket ? socket : socket.connect(opts);
  }
  // @ref LLP 0019.003#51-duplex-tcp — keep the TCP connection visible to
  // net.Server, then hand only the negotiated stream to the application.
  function acceptTls(raw) {
    const {handshakeTimeout} = tlsServers.get(this);
    const socket = new TLSSocket(raw, {[acceptedBy]:this, allowHalfOpen:this.allowHalfOpen,
      highWaterMark:this._opts.highWaterMark});
    const timer = handshakeTimeout ? setTimeout(() => {
      socket.destroy(error("ERR_TLS_HANDSHAKE_TIMEOUT", "TLS handshake timeout"));
    }, handshakeTimeout).unref() : undefined;
    const failed = err => {
      clearTimeout(timer);
      this.emit("tlsClientError", err, socket);
    };
    socket.once("error", failed);
    socket.once("secure", () => {
      clearTimeout(timer);
      socket.off("error", failed);
      this.emit("secureConnection", socket);
    });
  }
  function TlsServer(options = {}, listener) {
    if (!(this instanceof TlsServer)) return new TlsServer(options, listener);
    if (typeof options === "function") { listener = options; options = {}; }
    const {cert, key, ALPNProtocols, handshakeTimeout = 120000, requestCert, rejectUnauthorized,
      ...netOptions} = options;
    if (requestCert || Object.keys(netOptions).some(k => !["allowHalfOpen","pauseOnConnect",
        "highWaterMark","noDelay","keepAlive","keepAliveInitialDelay","blockList"].includes(k)))
      throw error("ERR_NOT_IMPLEMENTED", "Unsupported TLS server option");
    if (!Number.isFinite(handshakeTimeout) || handshakeTimeout < 0 || handshakeTimeout > 0x7fffffff)
      throw error("ERR_OUT_OF_RANGE", "Invalid handshakeTimeout", RangeError);
    net.Server.call(this, netOptions, acceptTls);
    const config = {cert:cert == null ? undefined : Buffer.from(cert),
      key:key == null ? undefined : Buffer.from(key), alpn:alpnList(ALPNProtocols), handshakeTimeout};
    host.httpsCheck(config.cert, config.key);
    tlsServers.set(this, config);
    if (listener) this.on("secureConnection", listener);
  }
  Object.setPrototypeOf(TlsServer, net.Server);
  Object.setPrototypeOf(TlsServer.prototype, net.Server.prototype);
  modules["node:tls"] = {TLSSocket, connect:connectTls, Server:TlsServer,
    createServer(options, listener) { return new TlsServer(options,listener); },
    convertALPNProtocols, SecureContext, createSecureContext,
    DEFAULT_MIN_VERSION:"TLSv1.2", DEFAULT_MAX_VERSION:"TLSv1.3"};

  class HttpsAgentImpl extends Agent {
    static initialize(opts) {
      Agent.call(this, opts);
      this.defaultPort = 443;
      this.protocol = "https:";
    }
    getName(opts = {}) {
      // Keep pools with different server names, trust roots or protocols separate.
      const alpn = alpnList(opts.ALPNProtocols)?.toString("hex");
      const identity = opts.secureContext != null ? contextId(opts.secureContext) :
        [bundle(opts.ca,"ca"),bundle(opts.cert,"cert"),opts.minVersion,opts.maxVersion];
      return super.getName(opts) + ":" + JSON.stringify([opts.servername, identity, alpn]);
    }
    createConnection(opts, cb) { return connectTls(opts); }
  }
  const HttpsAgent = agentConstructor(HttpsAgentImpl);
  const Server = handle._ctx.httpsServer(TLSSocket);
  const https = modules["node:https"] = {
    Server,
    createServer(options, listener) { return new Server(options, listener); },
    Agent: HttpsAgent,
    globalAgent: new HttpsAgent({keepAlive:true, scheduling:"lifo", timeout:5000}),
    request(input, options, callback) { return new ClientRequest(input, options, callback, https); },
    get(input, options, callback) { return https.request(input, options, callback).end(); },
  };
}

function httpCommon(WireParser,headers,Buffer,error,maxHeaderSize) {
  // @ref LLP 0019.003#52-http-client — the callback surface consumes
  // buffers supplied by JS. It owns no socket or native connection list.
  const {methods,token,invalid} = headers;
  const methodIds = new Map(methods.map((method,id) => [method,id]));
  // v26.7.0 exposes a compact methods array, but the parser's QUERY
  // number follows the reserved upgrade and RTSP method numbers.
  methodIds.set("QUERY",46);
  const longestMethod = Math.max(...methods.map(method => method.length));
  const reasons = {
    HPE_INVALID_METHOD:"Invalid method encountered",
    HPE_CLOSED_CONNECTION:"Data after `Connection: close`",
    HPE_INVALID_CONTENT_LENGTH:"Invalid character in Content-Length",
    HPE_INVALID_EOF_STATE:"Invalid EOF state",
    HPE_HEADER_OVERFLOW:"Header overflow",
    HPE_INVALID_CHUNK_SIZE:"Invalid character in chunk size",
    HPE_INVALID_HEADER_TOKEN:"Invalid header token",
  };
  class CallbackParser extends WireParser {
    constructor(owner,request,limit) {
      super();
      this.owner = owner;
      this.request = request;
      this.limit = Math.min(limit || maxHeaderSize,1048576);
      this.state = "head";
    }
    stopped() { return this.paused || this.failure; }
    fail(err,offset = 0,reason = reasons[err.code] || err.message) {
      let code = err.code;
      if (code === "HPE_INVALID_CONTENT_LENGTH" && this.state === "head" && this.buffer) {
        const head = this.buffer.subarray(0,this.limit).toString("latin1");
        const match = /\r\ncontent-length:[ \t]*[0-9]*/i.exec(head);
        if (match) {
          offset = match.index + match[0].length;
          if (head[offset] === "\r") {
            reason = "Empty Content-Length";
            offset += 2;
          }
        }
      } else if (code === "HPE_UNEXPECTED_CONTENT_LENGTH" && this.state === "head") {
        // The transport rejects all conflicts alike. The callback API
        // names the second field and reports its position.
        const head = this.buffer.subarray(0,this.limit).toString("latin1");
        const pattern = /\r\n(content-length|transfer-encoding):[ \t]*/gi;
        let previous, match;
        while ((match = pattern.exec(head))) {
          const length = match[1].toLowerCase() === "content-length";
          if (previous !== undefined && (length || previous)) {
            if (length && previous) {
              reason = "Duplicate Content-Length";
              offset = pattern.lastIndex;
            } else {
              code = length ? "HPE_INVALID_CONTENT_LENGTH" : "HPE_INVALID_TRANSFER_ENCODING";
              reason = length ? "Content-Length can't be present with Transfer-Encoding" :
                "Transfer-Encoding can't be present with Content-Length";
              offset = match.index + match[1].length + 3;
            }
            break;
          }
          previous = length;
        }
      }
      // Report the position in this execute() call, excluding previous fragments.
      const bytesParsed = Math.max(0,(this.current?.length || 0) - (this.buffer?.length || 0) + offset);
      this.failure = Object.assign(error(code,"Parse Error"),{
        reason,bytesParsed,
      });
      return this.failure;
    }
    complete() {
      this.state = this.upgrade ? "done" : "head";
      this.closed = !this.keepAlive;
      this.begun = false;
      this.owner[4]?.();
    }
    head(trailers) {
      const parser = this.owner;
      if (!this.begun) {
        let i = 0;
        while (this.buffer[i] === 13 || this.buffer[i] === 10) i++;
        if (i) this.buffer = this.buffer.subarray(i);
        if (!this.buffer.length) return false;
        if (this.closed) {
          this.fail(error("HPE_CLOSED_CONNECTION"),1);
          return false;
        }
        this.begun = true;
        parser[0]?.();
      }
      const request = this.request;
      if (request && !trailers) {
        const start = this.buffer.subarray(0,longestMethod + 1).toString("latin1");
        const word = start.split(" ",1)[0];
        if (!methodIds.has(word)) {
          let i = 0;
          while (i < word.length && methods.some(m => m.startsWith(word.slice(0,i+1)))) i++;
          if (i < start.length) {
            const known = methodIds.has(word.slice(0,i));
            this.fail(error("HPE_INVALID_METHOD"),i,known ? "Expected space after method" : undefined);
            return false;
          }
        }
      }
      const fields = this.fields(trailers,this.limit,request);
      if (!fields) return false;
      let headers = fields.slice(4);
      if (trailers) {
        if (headers.length) parser[1]?.(headers,"");
        this.complete();
        return true;
      }
      const status = request ? undefined : +fields[2];
      const method = request ? methodIds.get(fields[2]) : undefined;
      if (request && method === undefined) {
        this.fail(error("HPE_INVALID_METHOD"));
        return false;
      }
      if (!this.frame(fields,request,!request && (status < 200 || status === 204 || status === 304)))
        return false;
      let path = request ? fields[3] : undefined;
      // Node flushes 31 pairs at a time. The URL travels with the first
      // batch, and the completion callback receives no duplicate fields.
      if (headers.length > 62 && parser[1]) {
        for (let i=0; i<headers.length; i+=62)
          parser[1](headers.slice(i,i+62),i ? "" : path || "");
        headers = path = undefined;
      }
      const skip = parser[2]?.(+fields[1][0],+fields[1][2],headers,method,path,
        status,request ? undefined : fields[3],this.upgrade,this.keepAlive);
      if (skip === 2) this.upgrade = true;
      if (this.upgrade || skip === 1 || skip === true || (this.state === "fixed" && !this.remaining))
        this.complete();
      return true;
    }
    body(bytes) {
      this.owner[3]?.(Buffer.from(bytes));
      return true;
    }
    execute(data) {
      if (this.failure) return this.failure;
      this.current = data;
      try {
        this.buffer = this.buffer?.length ? Buffer.concat([this.buffer,data]) : data;
        this.pump();
        const rest = this.buffer?.length || 0;
        if (!rest || this.state === "done" || this.failure) this.buffer = null;
        else this.buffer = Buffer.from(this.buffer);
        return this.failure || (this.state === "done" ? Math.max(0,data.length-rest) : data.length);
      } finally { this.current = undefined; }
    }
    finish() {
      if (this.failure || this.state === "done") return;
      if (this.state === "until-close") this.complete();
      else if (this.begun) return this.fail(error("HPE_INVALID_EOF_STATE"));
    }
  }
  class HTTPParser {
    #decoder;
    initialize(type,resource,limit,flags) {
      if (type !== 1 && type !== 2) throw error("ERR_INVALID_ARG_VALUE","Invalid parser type",TypeError);
      if (flags) throw error("ERR_NOT_IMPLEMENTED","Lenient HTTP parsing is unavailable");
      this.#decoder = new CallbackParser(this,type === 1,limit);
    }
    execute(bytes) { return this.#decoder.execute(bytes); }
    finish() { return this.#decoder.finish(); }
    getCurrentBuffer() { return Buffer.from(this.#decoder.current || []); }
    pause() { this.#decoder.paused = true; }
    resume() { this.#decoder.paused = false; }
    remove() { if (this.#decoder) this.#decoder.state = "done"; }
    free() { this.#decoder = undefined; }
    close() { this.#decoder = undefined; }
  }
  Object.assign(HTTPParser,{REQUEST:1,RESPONSE:2,kOnMessageBegin:0,kOnHeaders:1,kOnHeadersComplete:2,
    kOnBody:3,kOnMessageComplete:4,kOnExecute:5,kOnTimeout:6,kLenientNone:0});
  return {
    HTTPParser, methods:methods.slice(), CRLF:"\r\n", chunkExpression:/(?:^|\W)chunked(?:$|\W)/i,
    continueExpression:/(?:^|\W)100-continue(?:$|\W)/i,
    _checkIsHttpToken:token, _checkInvalidHeaderChar:invalid,
  };
}
