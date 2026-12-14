// @ref LLP 0019.003#52-http-client — stream HTTP/1 over the standalone net.Socket transport.
export function init(host, handle) {
  const { modules, proc, Buffer, EventEmitter, SocketImpl, idleSockets } = handle._ctx;
  const net = modules["node:net"];
  const http = modules["node:http"];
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

  class Agent extends EventEmitter {
    constructor(options = {}) {
      super();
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
      this.maxTotalSockets = options.maxTotalSockets ?? Infinity;
      this.maxFreeSockets = options.maxFreeSockets || 256;
      this.totalSocketCount = 0;
      this.scheduling = options.scheduling || "lifo";
      if (!["lifo","fifo"].includes(this.scheduling))
        throw error("ERR_INVALID_ARG_VALUE", "Invalid scheduling option", TypeError);
      if (!(this.maxTotalSockets >= 1) || !(this.maxSockets >= 1))
        throw error("ERR_OUT_OF_RANGE", "Expected a positive socket limit", RangeError);
    }
    getName(opts = {}) {
      let name = (opts.host || "localhost") + ":" + (opts.port || "") + ":" + (opts.localAddress || "");
      if (opts.family === 4 || opts.family === 6) name += ":" + opts.family;
      if (opts.socketPath) name += ":" + opts.socketPath;
      return name;
    }
    createConnection(options, cb) { return net.createConnection(options); }
    addRequest(req, options) {
      const opts = connectOptions({...options, ...this.options});
      const key = this.getName(opts);
      req._agentKey = key;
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
      if ((this.sockets[key]?.length || 0) >= this.maxSockets || this.totalSocketCount >= this.maxTotalSockets) {
        (this.requests[key] ||= []).push(req);
        if (this.totalSocketCount >= this.maxTotalSockets) {
          const spare = Object.keys(this.freeSockets)[0];
          if (spare) this.freeSockets[spare][0].destroy();
        }
        return;
      }
      this.totalSocketCount++;
      let assigned = false;
      const assign = (err, socket) => {
        if (assigned) return;
        assigned = true;
        if (err) {
          this.totalSocketCount--;
          req.onSocket(null, err);
          this._dispatch();
          return;
        }
        (this.sockets[key] ||= []).push(socket);
        const onTimeout = () => {
          if (idleSockets.has(socket)) socket.destroy();
        };
        const detach = () => {
          socket.off("close", detach).off("agentRemove", detach).off("timeout", onTimeout);
          this._detachIdle(socket);
          remove(this.sockets, key, socket);
          remove(this.freeSockets, key, socket);
          this.totalSocketCount--;
          this._dispatch();
        };
        socket.on("close", detach).on("agentRemove", detach).on("timeout", onTimeout);
        req.onSocket(socket);
      };
      try {
        const socket = this.createConnection(opts, assign);
        if (socket) assign(null, socket);
      } catch (err) {
        if (!assigned) this.totalSocketCount--;
        throw err;
      }
    }
    _dispatch() {
      for (const key of Object.keys(this.requests)) {
        const list = this.requests[key];
        if (!list || (!this.freeSockets[key] &&
            (this.totalSocketCount >= this.maxTotalSockets || (this.sockets[key]?.length || 0) >= this.maxSockets))) continue;
        const req = list.shift();
        if (!list.length) delete this.requests[key];
        if (!req.destroyed) this.addRequest(req, req._options);
      }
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
      const key = req._agentKey;
      const reusable = !socket.destroyed && socket.readable && !socket.readableLength &&
        socket.writable && req.shouldKeepAlive;
      const needSlot = this.totalSocketCount >= this.maxTotalSockets && !this.requests[key] &&
        Object.keys(this.requests).length > 0;
      const keep = reusable && !needSlot && (this.keepAlive || this.requests[key]) &&
        (this.freeSockets[key]?.length || 0) < this.maxFreeSockets && this.keepSocketAlive(socket);
      socket._httpMessage = null;
      if (socket.destroyed) return;
      remove(this.sockets, key, socket);
      if (!keep) {
        socket.destroy();
      } else {
        // @ref LLP 0019.003#52-http-client — only custom streams need
        // a listener. Native TCP and TLS check before emitting input.
        const close = () => socket.destroy();
        idleSockets.set(socket, close);
        if (!(socket instanceof SocketImpl)) socket.on("readable", close);
        socket.once("error", close).once("end", close);
        (this.freeSockets[key] ||= []).push(socket);
        socket.resume();
        this._dispatch();
      }
      // Observers see the pool's decision, including rejection of a short hint.
      if (reusable) {
        this.emit("free", socket, req._options);
        socket.emit("free");
      }
    }
    destroy() {
      for (const table of [this.freeSockets, this.sockets])
        for (const list of Object.values(table)) for (const socket of list) socket.destroy();
    }
  }
  Agent.defaultMaxSockets = Infinity;

  function requestOptions(input, options) {
    const opts = Object.create(null);
    if (typeof input === "string") input = new URL(input);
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
      if (this.agent && typeof this.agent.addRequest !== "function")
        throw error("ERR_INVALID_ARG_TYPE", 'The "options.agent" property must be an Agent', TypeError);
      const protocol = this.protocol = opts.protocol || defaults.globalAgent.protocol;
      const expected = this.agent?.protocol || defaults.globalAgent.protocol;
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
      const defaultPort = opts.defaultPort || this.agent?.defaultPort || defaults.globalAgent.defaultPort;
      const port = opts.port = opts.port || defaultPort;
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
      this._queue = [];
      this._trailers = "";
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
        this.setHeader("Host", authority);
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
      if (this.hasHeader("expect") || Array.isArray(opts.headers)) this.flushHeaders();
      if (this.agent) this.agent.addRequest(this, opts);
      else {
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
      this._onError = bind(err => this._fail(err));
      socket.on("error", this._onError);
      proc.nextTick(() => {
        if (this.destroyed) return;
        this.socket = socket;
        socket._httpMessage = this;
        socket.parser = this._parser = new ResponseParser(this);
        this._data = bind(data => this._parser.receive(data));
        this._end = bind(() => this._parser.eof());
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
      validateTimeout(ms);
      if (cb) this.once("timeout", cb);
      this._timeoutMs = ms;
      if (this.socket) this._applyTimeout();
      return this;
    }
    _applyTimeout() {
      this._listenTimeout();
      const socket = this.socket;
      if (socket.connecting) socket.once("connect", () => socket.setTimeout(this._timeoutMs));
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
    _sendHead(length) {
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
        if (length !== undefined && !this._trailers) {
          pairs.push(["Content-Length", String(length)]);
          sized = true;
        } else {
          transfer = "chunked";
          pairs.push(["Transfer-Encoding", transfer]);
        }
      }
      this.chunkedEncoding = /\bchunked\b/i.test(transfer);
      this._hasBody = this.chunkedEncoding || sized;
      if (transfer !== undefined && sized)
        throw error("ERR_HTTP_CONTENT_LENGTH_MISMATCH", "Conflicting request body framing");
      let wire = this.method + " " + this.path + " HTTP/1.1\r\n";
      for (const [name,value] of pairs) wire += name + ": " + value + "\r\n";
      this.headersSent = true;
      this._enqueue(Buffer.from(wire + "\r\n", "latin1"));
    }
    flushHeaders() { if (!this.destroyed) this._sendHead(); }
    addTrailers(headers) {
      const entries = Array.isArray(headers) ? headerList(headers) : Object.entries(headers);
      this._trailers = "";
      for (const [name,value] of headerPairs(entries,this._uniqueHeaders))
        this._trailers += name + ": " + value + "\r\n";
    }
    cork() { this.writableCorked++; }
    uncork() { if (this.writableCorked) this.writableCorked--; this._flush(); }
    _enqueue(data, cb) {
      this.writableLength += data.length;
      this._pending++;
      this._queue.push({data, cb});
      this._flush();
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
        const data = count === 1 ? batch[0].data : Buffer.concat(batch.map(item => item.data),size);
        this.socket.write(data, err => {
          this.writableLength -= data.length;
          this._pending -= count;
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
      this._sendHead();
      if (!this._hasBody || !data.length) {
        if (callback) proc.nextTick(callback);
        return true;
      }
      if (this.chunkedEncoding) {
        this._enqueue(Buffer.concat([Buffer.from(data.length.toString(16) + "\r\n"), data, Buffer.from("\r\n")]), callback);
      } else this._enqueue(data, callback);
      if (this.writableLength >= this.writableHighWaterMark) this.writableNeedDrain = true;
      return !this.writableNeedDrain;
    }
    end(chunk, encoding, callback) {
      if (typeof chunk === "function") { callback = chunk; chunk = null; }
      if (typeof encoding === "function") { callback = encoding; encoding = undefined; }
      if (this.destroyed || this.writableEnded) return this;
      if (callback) this.once("finish", callback);
      const data = chunk == null ? null : bodyBytes(chunk, encoding);
      this._sendHead(data?.length || 0);
      if (data) this.write(data);
      if (this.chunkedEncoding) this._enqueue(Buffer.from("0\r\n" + this._trailers + "\r\n", "latin1"));
      this.writableEnded = true;
      this.writableCorked = 0;
      this._flush();
      return this;
    }
    _finish() {
      if (this.destroyed || this._pending || !this.writableEnded || this.writableFinished) return;
      this.writableFinished = true;
      this.writableNeedDrain = false;
      this.emit("finish");
      this._maybeRelease();
    }
    _maybeRelease() {
      if (!this.res?.readableEnded || this.destroyed) return;
      // An unframed request cannot send a body after the response ends.
      // Release a producer still waiting for the request to finish.
      if (!this.writableFinished) {
        if (!this._hasBody && !this.writableEnded) this.destroy();
        return;
      }
      proc.nextTick(() => {
        if (this.destroyed) return;
        const pool = this.agent?._release ? this.agent : null;
        this._detach(!!pool);
        this.destroyed = true;
        this._close();
        if (pool) pool._release(this, this.socket);
        else this.socket.destroy();
      });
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
        this.res.destroy(err);
        return;
      }
      this.destroy(err);
    }
    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this._detach();
      if (this.agent?.requests) remove(this.agent.requests, this._agentKey, this);
      this._assigned?.destroy();
      if (!err && !this.aborted && !this.res) err = hangup();
      proc.nextTick(() => {
        for (const item of this._queue.splice(0)) if (item.cb) item.cb(err || hangup());
        if (err) {
          if (failed.hasSubscribers) failed.publish({request:this,error:err});
          this.emit("error", err);
        }
        this._close();
      });
      // @ref LLP 0019.003#52-http-client — the request owns the caller's
      // error. A reader of the interrupted response sees a reset.
      if (this.res && !this.res.destroyed)
        this.res.destroy(this.res.complete ? undefined : error("ECONNRESET","aborted"));
      return this;
    }
  }

  // Consume a socket incrementally. Keep only incomplete framing and any unread
  // suffix of the current socket chunk when IncomingMessage signals backpressure.
  class ResponseParser {
    constructor(req) {
      this.req = req;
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
    head(trailers) {
      const req = this.req;
      let fields;
      try { fields = host.httpParseHead(this.buffer, trailers, req.maxHeaderSize); }
      catch (err) { req._fail(err); return false; }
      if (!fields) return false;
      this.buffer = this.buffer.subarray(+fields[0]);
      const raw = fields.slice(4, req.maxHeadersCount > 0 ? 4 + 2 * req.maxHeadersCount : undefined);
      if (trailers) {
        req.res._addHeaderLines(raw, true);
        this.complete();
        return false;
      }
      const res = new IncomingMessage(req.socket);
      res.httpVersionMajor = 1;
      res.httpVersionMinor = +fields[1];
      res.httpVersion = "1." + fields[1];
      res.statusCode = +fields[2];
      res.statusMessage = fields[3];
      res.joinDuplicateHeaders = !!req._options.joinDuplicateHeaders;
      res._addHeaderLines(raw);
      const status = res.statusCode;
      if (status < 200 && status !== 101) {
        if (status === 100) req.emit("continue");
        req.emit("information", {
          statusCode:status, statusMessage:res.statusMessage, httpVersion:res.httpVersion,
          httpVersionMajor:1, httpVersionMinor:res.httpVersionMinor,
          headers:res.headers, rawHeaders:res.rawHeaders,
        });
        return true;
      }
      res.req = req;
      if (req.method === "CONNECT" || status === 101) {
        const name = req.method === "CONNECT" ? "connect" : "upgrade";
        req.res = res;
        this.state = "done";
        req._detach();
        req.destroyed = true;
        req.socket.emit("agentRemove");
        if (!req.emit(name, res, req.socket, this.buffer)) req.socket.destroy();
        this.buffer = null;
        req._close();
        return false;
      }
      res._onConsumed = () => req._maybeRelease();
      res._cancelBody = () => req.destroy();
      res._pullBody = () => this.pull();

      // Framing is independent of how many fields were exposed to the user.
      let length, transfer = "", connection = "";
      for (let i = 4; i < fields.length; i += 2) {
        const value = fields[i + 1];
        switch (fields[i].toLowerCase()) {
          case "content-length": length = Number(value); break;
          case "transfer-encoding": transfer += "," + value; break;
          case "connection": connection += "," + value; break;
        }
      }
      if (/\bclose\b/i.test(connection) || (!res.httpVersionMinor && !/\bkeep-alive\b/i.test(connection)))
        req.shouldKeepAlive = false;
      if (req.method === "HEAD" || status === 204 || status === 304) {
        this.remaining = 0;
        this.state = "fixed";
      } else if (/,\s*chunked\s*$/i.test(transfer)) {
        this.state = "size";
      } else if (length !== undefined) {
        if (!Number.isSafeInteger(length)) {
          req._fail(error("HPE_INVALID_CONTENT_LENGTH", "Parse Error: Invalid content length"));
          return false;
        }
        this.state = "fixed";
        this.remaining = length;
      } else {
        this.state = "until-close";
        req.shouldKeepAlive = false;
      }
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
    pump() {
      const req = this.req;
      this.blocked = false;
      while (!req.destroyed && this.buffer?.length && this.state !== "done") {
        const buf = this.buffer;
        if (this.state === "head" || this.state === "trailers") {
          if (!this.head(this.state === "trailers")) return;
          continue;
        }
        if (this.state === "size") {
          const pos = buf.indexOf(10);
          if (pos < 0 && buf.length < maxHeaderSize) return;
          if (pos < 2 || pos >= maxHeaderSize || buf[pos - 1] !== 13)
            return req._fail(error("HPE_INVALID_CHUNK_SIZE", "Parse Error: Invalid chunk size"));
          const digits = buf.subarray(0, pos - 1).toString("latin1").split(";", 1)[0].trim();
          const n = parseInt(digits, 16);
          if (!/^[0-9a-f]+$/i.test(digits) || !Number.isSafeInteger(n))
            return req._fail(error("HPE_INVALID_CHUNK_SIZE", "Parse Error: Invalid chunk size"));
          this.buffer = buf.subarray(pos + 1);
          this.remaining = n;
          this.state = n ? "chunk" : "trailers";
          continue;
        }
        if (this.state === "boundary") {
          if (buf.length < 2) return;
          if (buf[0] !== 13 || buf[1] !== 10)
            return req._fail(error("HPE_CR_EXPECTED", "Parse Error: Invalid chunk ending"));
          this.buffer = buf.subarray(2);
          this.state = "size";
          continue;
        }
        const size = this.state === "until-close" ? buf.length : Math.min(buf.length, this.remaining);
        this.buffer = buf.subarray(size);
        const canRead = req.res.push(buf.subarray(0, size));
        if (this.state !== "until-close") {
          this.remaining -= size;
          if (!this.remaining) {
            if (this.state === "fixed") { this.complete(); return; }
            this.state = "boundary";
          }
        }
        if (!canRead) {
          this.blocked = true;
          req.socket.pause();
          return;
        }
      }
    }
  }

  function request(input, options, callback) {
    return new ClientRequest(input, options, callback);
  }
  function get(input, options, callback) {
    return request(input, options, callback).end();
  }
  Object.assign(http, {
    request, get, ClientRequest, Agent, maxHeaderSize,
    globalAgent: new Agent({keepAlive:true, scheduling:"lifo", timeout:5000}),
  });

  // @ref LLP 0019.003#52-http-client — verify the requested server name before handing off application bytes.
  function caBundle(ca) {
    if (ca == null) return undefined;
    return (Array.isArray(ca) ? ca : [ca]).map(item =>
      typeof item === "string" ? item : Buffer.from(item).toString("utf8")).join("\n");
  }
  function validateTls(opts) {
    if (opts.rejectUnauthorized === false || opts.checkServerIdentity ||
        opts.cert || opts.key || opts.pfx || opts.secureContext || opts.socket || opts.isServer)
      throw error("ERR_NOT_IMPLEMENTED", "Only verified TLS client connections on new sockets are supported");
  }
  handle._ctx.validateTls = validateTls;
  handle._ctx.caBundle = caBundle;
  class TLSSocket extends net.Socket {
    constructor(socket, opts = {}) {
      if (socket) throw error("ERR_NOT_IMPLEMENTED", "Upgrading an existing socket is unsupported");
      validateTls(opts);
      super(opts);
      this.encrypted = true;
      this.authorized = false;
      this._tlsName = this.servername = String(opts.servername || opts.host || "localhost");
      this._tlsCa = caBundle(opts.ca);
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
    const socket = new TLSSocket(null, opts);
    if (cb) socket.once("secureConnect", cb);
    return socket.connect(opts);
  }
  modules["node:tls"] = {TLSSocket, connect:connectTls};

  class HttpsAgent extends Agent {
    constructor(opts = {}) {
      super(opts);
      this.defaultPort = 443;
      this.protocol = "https:";
    }
    getName(opts = {}) {
      // Keep pools with different server names and trust roots separate.
      return super.getName(opts) + ":" + JSON.stringify([opts.servername, caBundle(opts.ca)]);
    }
    addRequest(req, opts) {
      validateTls({...opts, ...this.options});
      super.addRequest(req, opts);
    }
    createConnection(opts, cb) { return connectTls(opts); }
  }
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
