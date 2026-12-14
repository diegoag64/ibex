// Local Web-standard HTTP/1.1 server (`globalThis.Ibex.serve`, `LLP 0019.002`).
//
// Compiled and loaded ONLY under `#[cfg(feature = "net")]` (0 bytes in cli/crypto stubs).
// Uses non-blocking `try_send` + `HostPromise` backpressure on streaming `Response.body` so
// in-process `fetch()` <-> `Ibex.serve` streaming never deadlocks the single-threaded VM.
//
// @ref LLP 0019.002#3-public-api-globalthisibexserveoptions — Ibex.serve Web-standard API
// @ref LLP 0019.002#43-outbound-streaming-backpressure-deadlock-free-non-blocking — non-blocking streaming pump

export function init(host, handle) {
  const servers = new Map();       // serverId -> serverState
  const activeReqs = new Map();    // reqId -> { server, ac, reader, closed }

  function normalizeStringList(arr, optName) {
    if (arr === undefined || arr === null) return null;
    if (!Array.isArray(arr)) {
      throw new TypeError(`Ibex.serve: ${optName} must be an array of strings`);
    }
    const out = [];
    for (let i = 0; i < arr.length; i++) {
      out.push(String(arr[i]));
    }
    return out;
  }

  function finishReq(reqId, state) {
    if (state.finished) return;
    state.finished = true;
    // Finishing the response does not abort an unread upload. Keep
    // dispatching until EOF so the connection can be reused safely.
    if (state.upload && !state.upload.complete && (!state.upload.destroyed || state.discarding) && !state.closed) {
      if (state.upload.readableFlowing === null) state.upload.resume();
    } else activeReqs.delete(reqId);
    if (state.server.pending > 0) state.server.pending--;
  }

  async function pumpResponse(reqId, state, respVal) {
    let info;
    try {
      info = host.httpSrvTakeResponse(respVal);
    } catch (e) {
      throw e;
    }
    if (state.closed) {
      if (info.stream) {
        try { await info.stream.cancel("client disconnected"); } catch (_) {}
      }
      finishReq(reqId, state);
      return;
    }

    // Fast path: buffered or null-body Response in one host op (zero stream allocation).
    if (info.stream === null) {
      host.httpSrvRespondFull(reqId, info.status, info.statusText, info.headers, info.rawBytes);
      finishReq(reqId, state);
      return;
    }

    // Streaming path: flush headers immediately, then pump chunks with async backpressure.
    const opened = host.httpSrvRespHead(reqId, info.status, info.statusText, info.headers);
    if (!opened) {
      try { await info.stream.cancel("client disconnected"); } catch (_) {}
      finishReq(reqId, state);
      return;
    }

    const reader = info.stream.getReader();
    state.reader = reader;
    try {
      while (!state.closed) {
        const step = await reader.read();
        if (step.done) {
          if (!state.closed) host.httpSrvRespEnd(reqId);
          break;
        }
        const chunk = step.value;
        if (chunk === undefined || chunk === null) continue;
        let bytes;
        if (chunk instanceof Uint8Array) {
          bytes = chunk;
        } else if (ArrayBuffer.isView(chunk)) {
          bytes = new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
        } else if (chunk instanceof ArrayBuffer) {
          bytes = new Uint8Array(chunk);
        } else if (typeof chunk === "string") {
          bytes = new TextEncoder().encode(chunk);
        } else {
          throw new TypeError("Response ReadableStream chunk must be Uint8Array, ArrayBufferView, ArrayBuffer, or string");
        }
        if (bytes.byteLength === 0) continue;
        const ack = host.httpSrvRespChunk(reqId, bytes);
        if (ack === false) {
          try { await reader.cancel("client disconnected"); } catch (_) {}
          break;
        }
        if (ack !== true) {
          const ok = await ack;
          if (!ok) {
            try { await reader.cancel("client disconnected"); } catch (_) {}
            break;
          }
        }
      }
    } catch (e) {
      if (!state.closed) {
        host.httpSrvRespAbort(reqId);
      }
      try { await reader.cancel(e); } catch (_) {}
      throw e;
    } finally {
      try { reader.releaseLock(); } catch (_) {}
      state.reader = null;
      finishReq(reqId, state);
    }
  }

  function sendFallback500(reqId, state, err) {
    if (state.closed || state.finished) return;
    try {
      const msg = err && err.stack ? String(err.stack) : String(err);
      host.stderrWrite("Ibex.serve handler error: " + msg + "\n");
    } catch (_) {}
    try {
      host.httpSrvRespondFull(
        reqId,
        500,
        "Internal Server Error",
        [["content-type", "text/plain;charset=UTF-8"]],
        "Internal Server Error",
      );
    } catch (_) {}
    state.closed = true;
    if (state.response) state.response._transport?._detach(state.response);
    finishReq(reqId, state);
  }

  async function handleRequest(serverId, reqId, method, url, headerPairs, bodyOrNull) {
    const srv = servers.get(serverId);
    if (!srv) {
      host.httpSrvRespAbort(reqId);
      return;
    }
    const ac = new AbortController();
    const req = host.httpSrvMakeRequest(method, url, headerPairs, bodyOrNull, ac.signal);
    const state = { server: srv, ac, reader: null, closed: false, finished: false };
    activeReqs.set(reqId, state);
    srv.pending++;

    try {
      const resp = await srv.fetchFn(req, srv.api);
      await pumpResponse(reqId, state, resp);
    } catch (err) {
      if (state.closed || state.finished) {
        finishReq(reqId, state);
        return;
      }
      if (typeof srv.errorFn === "function") {
        try {
          const errResp = await srv.errorFn(err);
          await pumpResponse(reqId, state, errResp);
          return;
        } catch (err2) {
          sendFallback500(reqId, state, err2);
          return;
        }
      }
      sendFallback500(reqId, state, err);
    }
  }

  function onHttpConnection(serverId, id, ...endpoints) {
    const server = servers.get(serverId);
    if (!server?.onConnection) return host.httpSrvCloseConnection(id);
    server.unclaimed = null;
    server.onConnection(id, endpoints);
  }

  function onHttpRequest(serverId, reqId, method, url, headerPairs, bodyOrNull, connection, minor) {
    const srv = servers.get(serverId);
    if (!srv || !srv.onRequest) {
      handleRequest(serverId, reqId, method, url, headerPairs, bodyOrNull);
      return;
    }
    // Share the transport and lifecycle, preserving the raw path, header pairs and body.
    const state = { server: srv, closed: false };
    activeReqs.set(reqId, state);
    srv.pending++;
    try {
      srv.onRequest(reqId, method, url, headerPairs, bodyOrNull, state, () => finishReq(reqId, state), connection, minor);
    } catch (err) {
      if (state.finished) throw err;
      if (state.response && state.response.headersSent) state.response.destroy();
      else sendFallback500(reqId, state, err);
    }
  }

  function onHttpUpload(id, part) {
    const state = activeReqs.get(id);
    if (!state || state.closed) return;
    state.receive(part);
    if (state.upload.complete) {
      if (state.finished) activeReqs.delete(id);
      else if (state.upload.upgrade) finishReq(id, state);
    }
  }

  function onHttpClientClosed(reqId) {
    const state = activeReqs.get(reqId);
    if (!state || state.closed) return;
    state.closed = true;
    // The host may still be writing a rejection (e.g. a chunked 413).
    if (state.upload) {
      state.upload._cancelBody = undefined;
      if (state.finished) {
        activeReqs.delete(reqId);
        state.upload.destroy();
        return;
      }
    }
    if (state.response) {
      state.response.destroy();
      return;
    }
    if (state.upload) {
      state.upload.destroy();
      finishReq(reqId, state);
      return;
    }
    try { state.ac.abort(new DOMException("Client disconnected", "AbortError")); } catch (_) {}
    if (state.reader) {
      try { state.reader.cancel("client disconnected"); } catch (_) {}
    }
  }

  function listen(options, onRequest, tls, pipe, onConnection) {
    if (!options || typeof options !== "object") {
      throw new TypeError("Ibex.serve(options) requires an options object");
    }
    if (!onRequest && typeof options.fetch !== "function") {
      throw new TypeError("Ibex.serve: options.fetch must be a function");
    }
    if (options.error !== undefined && typeof options.error !== "function") {
      throw new TypeError("Ibex.serve: options.error must be a function");
    }
    const hostname = options.hostname !== undefined ? String(options.hostname) : "127.0.0.1";
    const port = options.port !== undefined ? Number(options.port) : 0;
    if (!Number.isInteger(port) || port < 0 || port > 65535) {
      throw new RangeError(`Ibex.serve: invalid port ${options.port}`);
    }
    const idleTimeout = options.idleTimeout !== undefined ? Number(options.idleTimeout) : 30;
    if (!Number.isFinite(idleTimeout) || idleTimeout < 0 || idleTimeout > 300) {
      throw new RangeError(`Ibex.serve: idleTimeout must be between 0 and 300 seconds`);
    }
    const maxBody = options.maxRequestBodyBytes !== undefined
      ? Number(options.maxRequestBodyBytes)
      : 4 * 1024 * 1024;
    if (!Number.isFinite(maxBody) || maxBody < 0 || maxBody > 64 * 1024 * 1024) {
      throw new RangeError("Ibex.serve: maxRequestBodyBytes must be between 0 and 67108864");
    }
    const maxConns = options.maxConnections !== undefined ? Number(options.maxConnections) : 64;
    if (!Number.isInteger(maxConns) || maxConns < 1 || maxConns > 1024) {
      throw new RangeError("Ibex.serve: maxConnections must be an integer between 1 and 1024");
    }
    const allowedHosts = normalizeStringList(options.allowedHosts, "allowedHosts");
    const allowedOrigins = normalizeStringList(options.allowedOrigins, "allowedOrigins");

    const bound = host.httpSrvListen(
      hostname,
      port,
      idleTimeout,
      Math.floor(maxBody),
      maxConns,
      allowedHosts,
      allowedOrigins,
      !!onRequest && !!host.httpSrvCloseConnection,
      tls !== undefined,
      tls?.cert,
      tls?.key,
      pipe?.path,
      pipe?.backlog,
      pipe?.mode,
      onConnection && options.headersTimeout,
      onConnection && options.requestTimeout,
      onConnection && options.connectionsCheckingInterval,
      onConnection && options.noDelay,
      onConnection && options.keepAlive,
      onConnection && options.keepAliveInitialDelay,
      options.requireHostHeader,
      onConnection && options.clusterToken,
      onConnection && options.incoming?._id,
      onConnection && options.head,
    );
    const serverId = bound.id;
    const boundHost = bound.hostname;
    const boundPort = bound.port;
    const urlHost = boundHost?.includes(":") ? `[${boundHost}]` : boundHost;
    const url = pipe ? undefined : `${tls ? "https" : "http"}://${urlHost}:${boundPort}/`;

    const srvState = {
      id: serverId,
      onRequest,
      onConnection,
      unclaimed: onConnection && options.incoming,
      fetchFn: options.fetch,
      errorFn: options.error,
      pending: 0,
      stopped: false,
      stopPromise: null,
      api: null,
    };

    const api = {
      get port() { return boundPort; },
      get hostname() { return boundHost; },
      get url() { return url; },
      get pendingRequests() { return srvState.pending; },
      stop(closeActiveConnections = false) {
        if (srvState.stopPromise) return srvState.stopPromise;
        srvState.stopped = true;
        srvState.stopPromise = Promise.resolve(host.httpSrvStop(serverId, !!closeActiveConnections)).then(() => {
          servers.delete(serverId);
        });
        return srvState.stopPromise;
      },
      ref() { host.httpSrvSetRef(serverId, true); },
      unref() { host.httpSrvSetRef(serverId, false); },
      [Symbol.asyncDispose]() { return api.stop(false); },
    };
    if (onRequest) api.getConnections = () => host.httpSrvConnections(serverId);
    srvState.api = api;
    servers.set(serverId, srvState);
    return api;
  }

  const onHttpConnectionClosed = installNodeHttp(host, handle._ctx, listen, onHttpClientClosed);
  function serve(options) { return listen(options, null); }
  const ibexNs = Object.freeze({ serve });
  globalThis.Ibex = ibexNs;

  return {
    onHttpConnection: handle._ctx.turn(onHttpConnection),
    onHttpRequest: handle._ctx.turn(onHttpRequest),
    onHttpUpload: handle._ctx.turn(onHttpUpload),
    onHttpClientClosed,
    onHttpConnectionClosed,
    onHttpServerStopped(serverId) {
      const server = servers.get(serverId);
      servers.delete(serverId);
      // The driver can refuse a handoff before publishing a connection.
      server?.unclaimed?.destroy();
    },
  };
}

// @ref LLP 0019.003#5-http-server — a second consumer of the bounded HTTP/1 transport.
function installNodeHttp(host, ctx, listen, onHttpClientClosed) {
  const {Date} = globalThis;
  const { EventEmitter, Readable, Writable, Buffer, modules, proc } = ctx;
  const {channel, tracingChannel} = modules["node:diagnostics_channel"];
  const serverListen = tracingChannel("net.server.listen");
  const serverSocket = channel("net.server.socket");
  const created = channel("http.server.response.created");
  const started = channel("http.server.request.start");
  const finished = channel("http.server.response.finish");
  const error = (code, message, Type = Error) => Object.assign(new Type(message), { code });

  // Hyper owns the descriptor. Never pass these connection IDs to the TCP operations.
  const connections = new Map();
  const secure = new WeakMap();
  const httpSocket = Base => class HttpSocket extends Base {
    constructor(server, id, local, port, peer, peerPort) {
      super();
      this._initHttp(server, id, local, port, peer, peerPort);
    }
    _initHttp(server, id, local, port, peer, peerPort) {
      this.server = server;
      this._connectionId = id;
      this.localAddress = local;
      this.localPort = port;
      this.localFamily = local === undefined ? undefined : local.includes(":") ? "IPv6" : "IPv4";
      this.remoteAddress = peer;
      this.remotePort = peerPort;
      this.remoteFamily = peer === undefined ? undefined : peer.includes(":") ? "IPv6" : "IPv4";
      if (server.timeout) this.setTimeout(server.timeout);
      this.on("timeout", () => {
        // @ref LLP 0019.003#5-http-server — run every applicable listener in order.
        const requestHandled = this._upload?.emit("timeout", this);
        const responseHandled = this._response?.emit("timeout", this);
        if (!server.emit("timeout", this) && !requestHandled && !responseHandled) this.destroy();
      });
    }
    // @ref LLP 0019.003#5-http-server — applications can finish pipelined
    // replies out of order. The oldest response owns the socket timer.
    _attach(response, upload) {
      response._requestNumber = this._requests;
      response._transport = this;
      this._upload = upload;
      if (this._response) (this._following ??= []).push(response);
      else {
        this._response = response;
        response.socket = this;
      }
    }
    _detach(response) {
      if (this._response !== response) {
        const index = this._following?.indexOf(response);
        if (index >= 0) this._following.splice(index,1);
        return;
      }
      this._response = null;
      while (this._following?.length && !this.destroyed) {
        const next = this._response = this._following.shift();
        next.socket = this;
        next.emit("socket",this);
        if (!next._finishPending) return;
        next._complete();
        this._response = null;
      }
      const {keepAliveTimeout: ms, keepAliveTimeoutBuffer: buffer} = this.server;
      if (Number.isFinite(ms) && ms > 0)
        this.setTimeout(ms + (Number.isFinite(buffer) && buffer >= 0 ? buffer : 1000));
    }
    get pending() { return this.destroyed; }
    connect() { throw error("ERR_SOCKET_ALREADY_BOUND", "HTTP socket is already connected"); }
    write(...args) {
      if (this._id) return super.write(...args);
      throw error("ERR_NOT_IMPLEMENTED", "Raw writes on HTTP sockets are unsupported");
    }
    end(chunk, encoding, callback) {
      if (this._id) return super.end(chunk, encoding, callback);
      if (typeof chunk === "function") { callback = chunk; chunk = undefined; }
      if (typeof encoding === "function") callback = encoding;
      if (chunk != null) this.write(chunk);
      if (callback) {
        if (this.writableFinished) proc.nextTick(callback);
        else this.once("finish", callback);
      }
      if (this.destroyed || this._endingHttp) return this;
      // @ref LLP 0019.003#5-http-server — res.end() can leave a body
      // in both queues. Drain those writes before closing the transport.
      // With no completed reply the peer can only observe an abort.
      if ((this._response && !this._response.writableEnded) ||
          this._following?.some(res => !res.writableEnded)) return this.destroy();
      this._endingHttp = this.writableEnded = true;
      this.writable = false;
      host.httpSrvCloseConnection(this._connectionId, false, true);
      return this;
    }
    _pull() { if (this._id && !this._connectionId) super._pull(); }
    _flush() { if (this._id) super._flush(); }
    _options(...args) {
      if (this._id) return super._options(...args);
      throw error("ERR_NOT_IMPLEMENTED", "HTTP socket options are unsupported");
    }
    destroy(err) {
      if (!this.destroyed && this._connectionId) host.httpSrvCloseConnection(this._connectionId);
      return super.destroy(err);
    }
  };
  const HttpSocket = httpSocket(ctx.SocketImpl || EventEmitter);

  // Node v26.7.0 spellings. Routers use these to enumerate routes and
  // supply a response body when no handler accepted the request.
  const METHODS = [
    "ACL", "BIND", "CHECKOUT", "CONNECT", "COPY", "DELETE", "GET", "HEAD", "LINK",
    "LOCK", "M-SEARCH", "MERGE", "MKACTIVITY", "MKCALENDAR", "MKCOL", "MOVE", "NOTIFY",
    "OPTIONS", "PATCH", "POST", "PROPFIND", "PROPPATCH", "PURGE", "PUT", "QUERY",
    "REBIND", "REPORT", "SEARCH", "SOURCE", "SUBSCRIBE", "TRACE", "UNBIND", "UNLINK",
    "UNLOCK", "UNSUBSCRIBE",
  ];
  const STATUS_CODES = {
    100: "Continue", 101: "Switching Protocols", 102: "Processing", 103: "Early Hints",
    200: "OK", 201: "Created", 202: "Accepted", 203: "Non-Authoritative Information",
    204: "No Content", 205: "Reset Content", 206: "Partial Content", 207: "Multi-Status",
    208: "Already Reported", 226: "IM Used",
    300: "Multiple Choices", 301: "Moved Permanently", 302: "Found", 303: "See Other",
    304: "Not Modified", 305: "Use Proxy", 307: "Temporary Redirect", 308: "Permanent Redirect",
    400: "Bad Request", 401: "Unauthorized", 402: "Payment Required", 403: "Forbidden",
    404: "Not Found", 405: "Method Not Allowed", 406: "Not Acceptable",
    407: "Proxy Authentication Required", 408: "Request Timeout", 409: "Conflict",
    410: "Gone", 411: "Length Required", 412: "Precondition Failed", 413: "Payload Too Large",
    414: "URI Too Long", 415: "Unsupported Media Type", 416: "Range Not Satisfiable",
    417: "Expectation Failed", 418: "I'm a Teapot", 421: "Misdirected Request",
    422: "Unprocessable Entity", 423: "Locked", 424: "Failed Dependency", 425: "Too Early",
    426: "Upgrade Required", 428: "Precondition Required", 429: "Too Many Requests",
    431: "Request Header Fields Too Large", 451: "Unavailable For Legal Reasons",
    500: "Internal Server Error", 501: "Not Implemented", 502: "Bad Gateway",
    503: "Service Unavailable", 504: "Gateway Timeout", 505: "HTTP Version Not Supported",
    506: "Variant Also Negotiates", 507: "Insufficient Storage", 508: "Loop Detected",
    509: "Bandwidth Limit Exceeded", 510: "Not Extended", 511: "Network Authentication Required",
  };

  function validateHeaderName(name, label = "Header name") {
    if (typeof name !== "string" || !/^[!#$%&'*+.^_`|~0-9a-z-]+$/i.test(name)) {
      const e = new TypeError(label + ' must be a valid HTTP token ["' + name + '"]');
      e.code = "ERR_INVALID_HTTP_TOKEN";
      throw e;
    }
  }
  function validateHeaderValue(name, value) {
    if (value === undefined) {
      const e = new TypeError('Invalid value "undefined" for header "' + name + '"');
      e.code = "ERR_HTTP_INVALID_HEADER_VALUE";
      throw e;
    }
    if (/[^\t\x20-\x7e\x80-\xff]/.test(String(value))) {
      const e = new TypeError('Invalid character in header content ["' + name + '"]');
      e.code = "ERR_INVALID_CHAR";
      throw e;
    }
  }

  // @ref LLP 0019.003#52-http-client — one public message type for both halves of HTTP.
  const singleHeaders = new Set(["age", "authorization", "content-length", "content-type",
    "etag", "expires", "from", "host", "if-modified-since", "if-unmodified-since",
    "last-modified", "location", "max-forwards", "proxy-authorization", "referer",
    "retry-after", "server", "user-agent"]);

  class IncomingMessage extends Readable {
    constructor(socket) {
      super();
      this.socket = socket;
      this.method = this.statusCode = this.statusMessage = null;
      this.url = "";
      this.headers = {};
      this.headersDistinct = Object.create(null);
      this.trailers = {};
      this.trailersDistinct = Object.create(null);
      this.rawHeaders = [];
      this.rawTrailers = [];
      this.complete = this.aborted = this.destroyed = this.closed = false;
      this.readableHighWaterMark = socket?.readableHighWaterMark || 65536;
    }
    get connection() { return this.socket; }
    set connection(socket) { this.socket = socket; }
    get readableEncoding() { return this._encoding; }
    get signal() {
      if (!this._ac) {
        this._ac = new AbortController();
        if (this.aborted) this._ac.abort();
      }
      return this._ac.signal;
    }
    _addHeaderLines(lines, trailers = false) {
      const headers = trailers ? this.trailers : this.headers;
      const distinct = trailers ? this.trailersDistinct : this.headersDistinct;
      const raw = trailers ? this.rawTrailers : this.rawHeaders;
      for (let i = 0; i < lines.length; i += 2) {
        const name = lines[i], value = lines[i+1], key = name.toLowerCase();
        raw.push(name, value);
        (distinct[key] ||= []).push(value);
        if (key === "set-cookie") (headers[key] ||= []).push(value);
        else if (!Object.hasOwn(headers, key)) {
          Object.defineProperty(headers, key, {value, writable:true, enumerable:true, configurable:true});
        }
        else if (this.joinDuplicateHeaders || !singleHeaders.has(key))
          headers[key] += (key === "cookie" ? "; " : ", ") + value;
      }
    }
    setTimeout(ms, callback) {
      if (callback) this.on("timeout", callback);
      this.socket?.setTimeout(ms);
      return this;
    }
    destroy(err, internal = false) {
      if (this.destroyed) return this;
      this.destroyed = true;
      if (!this.complete || !this.readableEnded) {
        this.aborted = true;
        this._ac?.abort();
        this.emit("aborted");
      }
      this.readableBuffer.length = this.readableLength = 0;
      this._cancelBody?.();
      if (this.req && !this.readableEnded) {
        if (err) this.errored = err;
        proc.nextTick(() => {
          this._close();
          if (err && (!internal || this.listenerCount("error"))) this.emit("error",err);
        });
        return this;
      }
      if (err) {
        this.errored = err;
        proc.nextTick(() => { if (this.listenerCount("error")) this.emit("error",err); });
      }
      this._close();
      return this;
    }
  }

  // @ref LLP 0019.003#5-http-server — each _read permits one more Hyper
  // frame. Pausing or reaching the high water mark stops the next pull.
  function startUpload(req, state, id) {
    state.upload = req;
    req._uploadId = id;
    const receive = part => {
      if (state.discarding && !Array.isArray(part)) {
        host.httpSrvRead(id);
        return;
      }
      req.socket?._touch();
      if (Array.isArray(part)) {
        req.complete = true;
        if (req.socket?._upload === req) req.socket._upload = null;
        req._addHeaderLines(part, true);
        req._cancelBody = undefined;
        req.push(null);
      } else req.push(Buffer.from(part.buffer, part.byteOffset, part.byteLength));
    };
    // Network callbacks inherit the server's context. A reader requesting
    // the next frame from inside middleware must not rebind the socket.
    state.receive = ctx.bindContext(receive);
    req._read = () => host.httpSrvRead(id);
    req._cancelBody = () => req.socket?.destroy();
    // @ref LLP 0019.003#5-http-server — stream.destroy(req) detaches
    // the input while leaving the socket available for the response.
    req._detachUpload = () => {
      if (req.complete || state.closed) return;
      state.discarding = true;
      if (req.socket?._upload === req) req.socket._upload = null;
      req.socket = null;
      req._cancelBody = undefined;
      if (!req._reading) host.httpSrvRead(id);
    };
  }

  function headerKey(name) {
    if (typeof name !== "string") throw ctx.argumentTypeError("name","string",name);
    return name.toLowerCase();
  }
  function headerList(headers) {
    if (Array.isArray(headers[0])) return headers;
    if (headers.length % 2)
      throw error("ERR_INVALID_ARG_VALUE", "The argument 'headers' is invalid", TypeError);
    const pairs = [];
    for (let i=0; i<headers.length; i+=2) pairs.push([headers[i],headers[i+1]]);
    return pairs;
  }
  // @ref LLP 0019.003#52-http-client — retain repeated pairs and wire
  // spelling. Only arrays within one field participate in joining.
  function headerPairs(pairs,unique) {
    const out = [];
    for (const [name,value] of pairs) {
      validateHeaderName(name);
      const key = name.toLowerCase();
      const values = Array.isArray(value) ? value : [value];
      const join = key === "cookie" || unique?.has(key);
      const parts = [];
      for (const item of values) {
        if (item === undefined) validateHeaderValue(name,item);
        const text = String(item);
        validateHeaderValue(name,text);
        if (join) parts.push(text);
        else out.push([name,text]);
      }
      if (join && parts.length) out.push([name,parts.join("; ")]);
    }
    return out;
  }
  function uniqueHeaders(names) {
    if (Array.isArray(names)) return new Set(names.map(headerKey));
  }
  ctx.httpHeaders = {headerList,headerPairs,uniqueHeaders};

  function initOutgoing(msg) {
    msg.headersSent = msg.writableEnded = msg.writableFinished = false;
    msg.writableNeedDrain = msg.destroyed = msg.closed = false;
    msg._headers = Object.create(null);
    msg._names = Object.create(null);
  }
  class OutgoingMessage extends Writable {
    constructor() {
      super();
      initOutgoing(this);
    }
    get finished() { return this.writableEnded; }
    get writable() { return !this.destroyed && !this.writableEnded; }
    // @ref LLP 0019.003#5-http-server — snapshot values when addTrailers is
    // called. A later call replaces the pending fields, even after writeHead.
    addTrailers(headers) {
      const entries = Array.isArray(headers) ? headerList(headers) : Object.entries(headers);
      this._trailerPairs = headerPairs(entries,this._server?._uniqueHeaders || this._uniqueHeaders);
    }
    _trailerBlock() {
      return (this._trailerPairs || []).map(([k,v]) => k + ": " + v + "\r\n").join("");
    }
    setTimeout(ms, callback) {
      if (callback) this.on("timeout", callback);
      if (this.socket) this.socket.setTimeout(ms);
      else this.once("socket", socket => socket.setTimeout(ms));
      return this;
    }
    get connection() { return this.socket; }
    set connection(socket) { this.socket = socket; }
    _checkHeaders(action = "set") {
      if (this.headersSent)
        throw error("ERR_HTTP_HEADERS_SENT", "Cannot "+action+" headers after they are sent to the client");
    }
    setHeader(name, value) {
      this._checkHeaders();
      validateHeaderName(name);
      if (Array.isArray(value)) {
        for (const item of value) validateHeaderValue(name, item);
      } else validateHeaderValue(name, value);
      const key = name.toLowerCase();
      this._names[key] = name;
      this._headers[key] = value;
      return this;
    }
    appendHeader(name, value) {
      this._checkHeaders("append");
      const current = this.getHeader(name);
      if (current === undefined) return this.setHeader(name,value);
      return this.setHeader(this._names[name.toLowerCase()], [].concat(current,value));
    }
    setHeaders(headers) {
      this._checkHeaders();
      if (!(headers instanceof Map) && !(headers instanceof Headers))
        throw ctx.argumentTypeError("headers","Headers or Map",headers);
      const cookies = [];
      for (const [key, value] of headers) {
        if (headerKey(key) === "set-cookie") cookies.push(...(Array.isArray(value) ? value : [value]));
        else this.setHeader(key,value);
      }
      if (cookies.length) this.setHeader("Set-Cookie",cookies);
      return this;
    }
    getHeader(name) { return this._headers[headerKey(name)]; }
    _headerPairs(unique) {
      return headerPairs(this.getHeaderNames().map(key => [this._names[key],this._headers[key]]),unique);
    }
    getHeaderNames() { return Object.keys(this._headers); }
    getRawHeaderNames() { return Object.values(this._names); }
    getHeaders() { return Object.assign(Object.create(null), this._headers); }
    hasHeader(name) { return Object.hasOwn(this._headers, headerKey(name)); }
    removeHeader(name) {
      this._checkHeaders("remove");
      const key = headerKey(name);
      if (key === "connection") this._removedConnection = true;
      if (key === "content-length") this._removedLength = true;
      if (key === "transfer-encoding") this._removedTransfer = true;
      if (key === "date") this.sendDate = false;
      delete this._names[key];
      delete this._headers[key];
    }
  }

  function initResponse(res, req, id, done) {
    res.req = req;
    res.socket = null;
    res.statusCode = 200;
    res.sendDate = true;
    res._id = id;
    res._done = done;
    res._hasBody = req.method !== "HEAD";
    res._queue = [];
    res._queuedBytes = 0;
  }
  class ServerResponseImpl extends OutgoingMessage {
    [EventEmitter.captureRejectionSymbol](err) {
      this.socket?.destroy(err);
      this.destroy();
    }
    constructor(req, id, done) {
      super();
      initResponse(this, req, id, done);
    }
    assignSocket(socket) {
      if (this.socket || socket._httpMessage) throw error("ERR_HTTP_SOCKET_ASSIGNED", "Socket already assigned");
      socket._httpMessage = this;
      this.socket = socket;
      this.emit("socket", socket);
    }
    detachSocket(socket) {
      if (socket !== this.socket || socket._httpMessage !== this) return;
      socket._httpMessage = null;
      this.socket = null;
    }
    _implicitHeader() {
      this.writeHead(this.statusCode);
    }
    writeContinue(callback) {
      // Hyper sends 100 Continue when its body is first polled. Keep
      // the body buffered in Readable until the handler attaches.
      if (!this._expectContinue) {
        throw error("ERR_NOT_IMPLEMENTED", "Unsolicited 100 Continue is unavailable");
      }
      this.req.read(0);
      if (callback) proc.nextTick(callback);
    }
    writeHead(status, reason, headers) {
      this._checkHeaders("write");
      const code = Number(status);
      if (!Number.isInteger(code) || code < 200 || code > 999) {
        const value = typeof status === "string" ? status : modules["node:util"].inspect(status);
        throw error("ERR_HTTP_INVALID_STATUS_CODE", "Invalid status code: " + value, RangeError);
      }
      this.statusCode = status = code;
      if (typeof reason === "string") this.statusMessage = reason;
      else if (reason != null) headers = reason;
      if (this.statusMessage === undefined) this.statusMessage = STATUS_CODES[status] || "unknown";
      validateHeaderValue("statusMessage", this.statusMessage);
      if (Array.isArray(headers)) {
        const entries = headerList(headers);
        // writeHead replaces an earlier setHeader once per name while
        // retaining all occurrences supplied by writeHead itself.
        for (const [name] of entries) {
          validateHeaderName(name);
          delete this._headers[name.toLowerCase()];
          delete this._names[name.toLowerCase()];
        }
        for (const [name,value] of entries) this.appendHeader(name,value);
      } else if (headers) {
        for (const k of Object.keys(headers)) this.setHeader(k, headers[k]);
      }
      const pairs = this._headerPairs(this._server?._uniqueHeaders);
      if (!this.hasHeader("date") && this.sendDate !== false) pairs.push(["Date", new Date().toUTCString()]);
      this._hasBody = this.req.method !== "HEAD" && status !== 204 && status !== 304;
      const implicit = this._hasBody && !this.hasHeader("content-length") && !this.hasHeader("transfer-encoding");
      const knownLength = implicit && !this._removedLength && this._endBytes !== undefined && !this.hasHeader("trailer");
      this._closeDelimited = implicit && !knownLength && this._removedTransfer && this.req.httpVersionMinor === 1;
      // @ref LLP 0019.003#5-http-server — advertise the per-socket
      // request limit and omit keep-alive hints on the final reply.
      if (this._server && !this._removedConnection && !this.hasHeader("connection")) {
        const {keepAliveTimeout:idle, maxRequestsPerSocket:max} = this._server;
        const requested = this.req.headers.connection;
        const close = this._closeDelimited || this.req.httpVersionMinor === 0 && !/\bkeep-alive\b/i.test(requested) ||
          /(?:^|,)\s*close\s*(?:,|$)/i.test(requested) ||
          (status === 204 || status === 304) && /\bchunked\b/i.test(this.getHeader("transfer-encoding"));
        this._lastAllowed = !close && max > 0 && this._requestNumber >= max;
        pairs.push(["Connection", close || this._lastAllowed ? "close" : "keep-alive"]);
        if (!close && !this._lastAllowed && idle > 0 && !this.hasHeader("keep-alive")) {
          const limit = max > 0 ? ", max=" + max : "";
          pairs.push(["Keep-Alive", "timeout=" + Math.floor(idle / 1000) + limit]);
        }
      }
      if (this.hasHeader("trailer") && (this._closeDelimited || !this._hasBody || this.hasHeader("content-length") ||
          this.hasHeader("transfer-encoding") && !/\bchunked\b/i.test(this.getHeader("transfer-encoding")))) {
        throw error("ERR_HTTP_TRAILER_INVALID", "Trailers are invalid with this transfer encoding");
      }
      if (knownLength) pairs.push(["Content-Length", String(this._endBytes)]);
      this.chunkedEncoding = this._hasBody && this.req.httpVersionMinor !== 0 &&
        !this._closeDelimited && !knownLength && !this.hasHeader("content-length") &&
        (!this.hasHeader("transfer-encoding") || /\bchunked\b/i.test(this.getHeader("transfer-encoding")));
      if (this._id === undefined) {
        // A user-created response can write to an assigned Writable. It
        // has no transport ID and must never enter the Hyper operations.
        if (!this.socket) throw error("ERR_SOCKET_CLOSED", "Response has no socket");
        if (!this.hasHeader("connection")) pairs.push(["Connection", "close"]);
        if (this.chunkedEncoding && !this.hasHeader("transfer-encoding")) {
          pairs.push(["Transfer-Encoding", "chunked"]);
        }
        this._header = "HTTP/1.1 " + status + " " + this.statusMessage + "\r\n" +
          pairs.map(([k, v]) => k + ": " + v + "\r\n").join("") + "\r\n";
      } else {
        this._pendingHead = {status, message:this.statusMessage, pairs};
      }
      this.headersSent = true;
      return this;
    }
    // @ref LLP 0019.003#5-http-server — writeHead commits the fields.
    // The first write, end or explicit flush publishes them to the peer.
    flushHeaders() {
      if (this.destroyed) return;
      if (this._headerSent) {
        if (this._id === undefined) this.socket.write("");
        return;
      }
      if (!this.headersSent) this._implicitHeader();
      this._sendHead();
    }
    _sendHead(first) {
      this._headerSent = true;
      if (this._id === undefined) {
        this.socket.write(this._header, "latin1");
        return;
      }
      const {status,message,pairs} = this._pendingHead;
      this._pendingHead = null;
      // Give an already resumed upload its first read before publishing an
      // early response. A paused reader remains in control of its demand.
      if (!this.req.complete && this.req.readableFlowing) this.req.read(0);
      this.socket?._touch();
      if (this._lastAllowed) this._transport._exhausted = true;
      if (!host.httpSrvRespHead(this._id, status, message, pairs, this._hasBody,
          this._hasBody && first?.length ? first : undefined, this._endBytes !== undefined && !this.chunkedEncoding,
          this._lastAllowed, this.chunkedEncoding, this._closeDelimited)) this.destroy();
    }
    write(chunk, encoding, callback) {
      if (this.writableEnded) throw error("ERR_STREAM_WRITE_AFTER_END", "write after end");
      if (typeof encoding === "function") { callback = encoding; encoding = undefined; }
      const bytes = typeof chunk === "string" ? Buffer.from(chunk, encoding) : chunk;
      if (!(bytes instanceof Uint8Array)) throw new TypeError("Expected string or Uint8Array");
      if (!this.headersSent) this._implicitHeader();
      if (!this._hasBody && this._server?.rejectNonStandardBodyWrites)
        throw error("ERR_HTTP_BODY_NOT_ALLOWED","Adding content for this request method or response status is not allowed.");
      if (this.destroyed) return false;
      const first = !this._headerSent;
      if (first) this._sendHead(bytes);
      if (this.destroyed) return false;
      if (!bytes.length || !this._hasBody || (first && this._id !== undefined)) {
        if (callback) proc.nextTick(callback);
        return true;
      }
      if (this._id === undefined) {
        const frame = this.chunkedEncoding ? Buffer.concat([
          Buffer.from(bytes.length.toString(16) + "\r\n"), bytes, Buffer.from("\r\n"),
        ]) : bytes;
        const ok = this.socket.write(frame, callback);
        if (!ok && !this.writableNeedDrain) {
          this.writableNeedDrain = true;
          this.socket.once("drain", () => {
            this.writableNeedDrain = false;
            if (this.writableEnded) this._finish();
            else this.emit("drain");
          });
        }
        return ok;
      }
      // One pending reservation per response. Bound the backlog if a writer ignores false.
      if (this.writableNeedDrain) {
        if (this._queue.length >= 1024 || this._queuedBytes + bytes.length > 4194304) {
          this.destroy();
          throw error("ERR_STREAM_BUFFER_FULL", "Wait for drain before writing more data");
        }
        this._queue.push({ bytes, callback });
        this._queuedBytes += bytes.length;
        return false;
      }
      return this._send(bytes, callback);
    }
    _send(bytes, callback) {
      const ack = host.httpSrvRespChunk(this._id, bytes);
      if (ack === false) { this.destroy(); return false; }
      if (ack === true) {
        this.socket?._touch();
        if (callback) proc.nextTick(callback);
        return true;
      }
      this.writableNeedDrain = true;
      ack.then(ok => {
        if (!ok || this.destroyed) { this.destroy(); return; }
        this.socket?._touch();
        if (callback) proc.nextTick(callback);
        while (this._queue.length) {
          const next = this._queue.shift();
          this._queuedBytes -= next.bytes.length;
          if (!this._send(next.bytes, next.callback)) return;
        }
        this.writableNeedDrain = false;
        if (this.writableEnded) this._finish();
        else this.emit("drain");
      });
      return false;
    }
    end(chunk, encoding, callback) {
      if (this.writableEnded || this.destroyed) return this;
      if (typeof chunk === "function") { callback = chunk; chunk = undefined; }
      if (typeof encoding === "function") { callback = encoding; encoding = undefined; }
      if (callback) this.once("finish", callback);
      if (!this._headerSent) {
        if (typeof chunk === "string") chunk = Buffer.from(chunk, encoding);
        if (chunk == null || chunk instanceof Uint8Array) this._endBytes = chunk?.byteLength ?? 0;
      }
      if (chunk != null) this.write(chunk, encoding);
      else if (!this._headerSent) this.flushHeaders();
      this.writableEnded = true;
      if (!this.writableNeedDrain && !this.destroyed) this._finish();
      return this;
    }
    _finish() {
      if (this._id === undefined) {
        this.socket.write(this.chunkedEncoding ? "0\r\n" + this._trailerBlock() + "\r\n" : "", "latin1", () => {
          this.writableFinished = true;
          this.emit("finish");
        });
        return;
      }
      host.httpSrvRespEnd(this._id, this.chunkedEncoding ? this._trailerPairs : undefined);
      if (this._transport && this._transport._response !== this) {
        this._finishPending = true;
        return;
      }
      this._complete();
      this._transport?._detach(this);
    }
    _complete() {
      this._finishPending = false;
      this._done();
      this.writableFinished = true;
      // A close-delimited response ends the socket even when the application
      // removed the Connection field.
      if (this.socket && (this._closeDelimited ||
          this.req.httpVersionMinor === 0 && !/\bkeep-alive\b/i.test(this.req.headers.connection))) {
        this.socket.writableEnded = true;
        this.socket.writable = false;
      }
      proc.nextTick(() => {
        if (finished.hasSubscribers) finished.publish({
          request:this.req, response:this, server:this._server, socket:this.req.socket,
        });
        this.emit("finish");
        this.closed = true;
        this.emit("close");
      });
    }
    destroy(err) {
      if (this.destroyed || this.writableFinished) return this;
      this.destroyed = true;
      this._queue.length = 0;
      if (this._id === undefined) {
        this.socket?.destroy(err);
        return this;
      }
      this._transport?._detach(this);
      this.req.destroy();
      host.httpSrvRespAbort(this._id);
      this._done();
      if (err) this.emit("error", err);
      this.closed = true;
      this.emit("close");
      return this;
    }
  }

  // @ref LLP 0019.003#5-http-server — support util.inherits subclasses that initialize in place.
  function ServerResponse(req, id, done) {
    if (!new.target && this instanceof ServerResponse) {
      Writable.call(this);
      initOutgoing(this);
      initResponse(this, req);
      return this;
    }
    return Reflect.construct(ServerResponseImpl, [req, id, done], new.target || ServerResponse);
  }
  Object.setPrototypeOf(ServerResponse, OutgoingMessage);
  ServerResponse.prototype = ServerResponseImpl.prototype;
  Object.defineProperty(ServerResponse.prototype, "constructor", {value:ServerResponse});

  function timeoutOption(options, key, fallback) {
    const value = options?.[key];
    if (value === undefined) return fallback;
    if (typeof value !== "number")
      throw error("ERR_INVALID_ARG_TYPE", `The "${key}" argument must be of type number`, TypeError);
    if (!Number.isSafeInteger(value) || value < 0)
      throw error("ERR_OUT_OF_RANGE", `The value of "${key}" must be a non-negative safe integer`, RangeError);
    return value;
  }
  const serverOptions = ["rejectNonStandardBodyWrites","requireHostHeader","joinDuplicateHeaders","uniqueHeaders","shouldUpgradeCallback", "keepAliveTimeout", "keepAliveTimeoutBuffer",
    "headersTimeout", "requestTimeout", "connectionsCheckingInterval", "noDelay", "keepAlive", "keepAliveInitialDelay"];
  class ServerImpl extends EventEmitter {
    // @ref LLP 0019.003#5-http-server — never include headers from
    // a failed handler in a replacement response. Once committed the
    // status cannot change, even while writeHead is waiting for data.
    [EventEmitter.captureRejectionSymbol](err,event,req,res) {
      if (event !== "request") {
        if (event === "connection") req.destroy(err);
        else this.emit("error",err);
      } else if (res.headersSent || res.writableEnded) {
        if (!res.writableFinished) res.socket?.destroy();
        res.destroy();
      } else {
        for (const name of res.getHeaderNames()) res.removeHeader(name);
        res.statusCode = 500;
        res.end(STATUS_CODES[500]);
      }
    }
    constructor(options, listener) {
      super();
      if (typeof options === "function") { listener = options; options = undefined; }
      else if (options) {
        if (Object.keys(options).some(k => !serverOptions.includes(k)))
          throw error("ERR_NOT_IMPLEMENTED", "Unsupported HTTP server option");
        if (options.shouldUpgradeCallback !== undefined && typeof options.shouldUpgradeCallback !== "function")
          throw new TypeError("shouldUpgradeCallback must be a function");
        this.shouldUpgradeCallback = options.shouldUpgradeCallback;
        for (const key of ["requireHostHeader","joinDuplicateHeaders","rejectNonStandardBodyWrites"]) {
          if (options[key] !== undefined && typeof options[key] !== "boolean")
            throw ctx.argumentTypeError("options."+key,"boolean",options[key]);
        }
      }
      this.rejectNonStandardBodyWrites = options?.rejectNonStandardBodyWrites;
      this.requireHostHeader = options?.requireHostHeader !== false;
      this.joinDuplicateHeaders = options?.joinDuplicateHeaders;
      this._uniqueHeaders = uniqueHeaders(options?.uniqueHeaders);
      this.listening = false;
      this.timeout = 0;
      this.maxRequestsPerSocket = 0;
      this.noDelay = options?.noDelay !== false;
      this.keepAlive = !!options?.keepAlive;
      this.keepAliveInitialDelay = timeoutOption(options,"keepAliveInitialDelay",0);
      this.requestTimeout = timeoutOption(options, "requestTimeout", 300000);
      this.headersTimeout = timeoutOption(options, "headersTimeout", Math.min(this.requestTimeout, 60000));
      this.connectionsCheckingInterval = timeoutOption(options, "connectionsCheckingInterval", 30000);
      if (this.requestTimeout > 0 && this.headersTimeout > this.requestTimeout)
        throw error("ERR_OUT_OF_RANGE", "headersTimeout must not exceed requestTimeout", RangeError);
      this.keepAliveTimeout = timeoutOption(options, "keepAliveTimeout", 5000);
      this.keepAliveTimeoutBuffer = timeoutOption(options, "keepAliveTimeoutBuffer", 1000);
      if (listener) this.on("request", listener);
    }
    setTimeout(ms, callback) {
      this.timeout = ms;
      if (callback) this.on("timeout", callback);
      return this;
    }
    _disconnected(socket) { connections.delete(socket._connectionId); }
    // @ref LLP 0019.003#5-http-server — a partially parsed request is
    // busy even before the VM sees a request event. Ask the transport.
    closeIdleConnections() {
      for (const [id, socket] of connections)
        if (socket.server === this) host.httpSrvCloseConnection(id, true);
    }
    closeAllConnections() {
      for (const socket of connections.values())
        if (socket.server === this) socket.destroy();
    }
    getConnections(cb) {
      const count = this._server?.getConnections() ?? 0;
      proc.nextTick(() => cb(null, count));
      return this;
    }
    listen(port, hostname, callback) {
      if (this._server || ctx.clusterServers?.has(this))
        throw error("ERR_SERVER_ALREADY_LISTEN", "Server is already listening");
      if (typeof hostname === "function") { callback = hostname; hostname = undefined; }
      if (typeof port === "function") { callback = port; port = 0; }
      let pipe;
      let exclusive = false;
      if (typeof port === "string" && !(Number(port) >= 0)) {
        port = {path:port, backlog:hostname};
        hostname = undefined;
      }
      if (serverListen.asyncStart.hasSubscribers) {
        const options = port && typeof port === "object" ? port : {port, host:hostname};
        serverListen.asyncStart.publish({server:this, options});
      }
      if (port && typeof port === "object") {
        // Frameworks attach their own metadata to TCP listen options.
        exclusive = !!port.exclusive;
        if (port.port == null && port.path != null) {
          if (!ctx.pipeOptions) throw error("ERR_NOT_IMPLEMENTED", "Local sockets require standalone networking");
          pipe = ctx.pipeOptions(port);
        }
        if ((!pipe && port.port == null && Object.keys(port).some(k => k !== "host" && k !== "port")) ||
            (!pipe && port.backlog != null) || ["fd", "handle",
            "ipv6Only", "reusePort", "signal"].some(k => port[k] != null)) {
          throw error("ERR_NOT_IMPLEMENTED", "Unsupported HTTP listen options");
        }
        hostname = port.host;
        port = port.port;
      }
      if (port === undefined) port = 0;
      if (!Number.isInteger(Number(port)) || port < 0 || port > 65535) {
        throw error("ERR_SOCKET_BAD_PORT", "Invalid TCP port " + port);
      }
      if (ctx.clusterListen && !exclusive) {
        const host = hostname == null || hostname === "localhost" ? "127.0.0.1" : hostname;
        const options = pipe ? {path:pipe.path, backlog:pipe.backlog,
          readableAll:!!(pipe.mode & 0o444), writableAll:!!(pipe.mode & 0o222)} : {host,port:Number(port)};
        ctx.clusterListen(this, options, (err, binding) => {
          const local = binding?.address;
          this._listen(local?.port ?? port, local?.address ?? hostname, callback, pipe, err, binding?.token);
        });
        return this;
      }
      return this._listen(port, hostname, callback, pipe);
    }
    // @ref LLP 0019.003#5-http-server — a worker can hand an accepted
    // socket to an HTTP server without opening another listening port.
    emit(name, ...args) {
      const socket = args[0];
      if (name !== "connection" || !ctx.SocketImpl || !(socket instanceof ctx.SocketImpl) ||
          !socket._id || socket._connectionId || socket.encrypted || secure.has(this))
        return super.emit(name, ...args);
      const owner = socket.server;
      if (owner && owner !== this) socket.once("close", () => owner._disconnected(socket));
      socket.server = this;
      super.emit(name, ...args);
      if (!socket.destroyed && socket._id)
        this._listen(socket.localPort ?? 0, socket.localAddress, undefined, undefined, undefined, undefined, socket);
      return true;
    }
    _listen(port, hostname, callback, pipe, failure, clusterToken, incoming) {
      try {
        if (failure) throw failure;
        const tls = secure.get(this);
        const accept = (cid, endpoints) => {
          const Socket = tls ? tls.Socket : HttpSocket;
          if (incoming?.destroyed) { host.httpSrvCloseConnection(cid); return; }
          const socket = incoming || new Socket(this, cid, ...endpoints);
          if (incoming) {
            Object.setPrototypeOf(socket, Socket.prototype);
            socket._initHttp(this, cid, ...endpoints);
          }
          connections.set(cid, socket);
          if (!incoming) this.emit("connection", socket);
          if (serverSocket.hasSubscribers) serverSocket.publish({socket});
          if (tls && !socket.destroyed) this.emit("secureConnection", socket);
        };
        const request = (id, method, url, pairs, body, state, done, cid, minor) => {
          const socket = connections.get(cid);
          if (cid && (!socket || socket.destroyed)) {
            host.httpSrvRespAbort(id);
            done();
            return;
          }
          if (socket) {
            // Reset an idle keep-alive timer, but preserve the active
            // response's timeout when more requests arrive behind it.
            if (socket._requests && !socket._response) socket.setTimeout(this.timeout);
            else socket._touch();
            socket._requests = (socket._requests || 0) + 1;
          }
          const req = new IncomingMessage(socket || null);
          req.httpVersionMajor = 1;
          req.httpVersionMinor = minor;
          req.httpVersion = "1." + minor;
          req.method = method;
          req.url = url.slice(url.indexOf("/", url.indexOf("://") + 3));
          req.joinDuplicateHeaders = this.joinDuplicateHeaders;
          for (const pair of pairs) req._addHeaderLines(pair);
          if (body === undefined) startUpload(req, state, id);
          else {
            req.complete = true;
            if (body?.length) req.push(Buffer.from(body));
            req.push(null);
          }
          // No more application dispatch on an exhausted connection.
          // A pipelined request still gets a response in wire order.
          if (socket && (socket._exhausted || this.maxRequestsPerSocket > 0 &&
              socket._requests > this.maxRequestsPerSocket)) {
            const res = state.response = new ServerResponse(req, id, done);
            res._server = this;
            socket._attach(res, state.upload);
            this.emit("dropRequest", req, socket);
            // Read the rejected upload under the same body budget and
            // deadline before allowing a subsequent pipelined request.
            const reject = () => {
              if (res.destroyed) return;
              res.writeHead(503);
              res.end();
            };
            if (req.complete) reject();
            else {
              req.once("end", reject);
              req.resume();
            }
            return;
          }
          if (socket && !socket.destroyed && req.headers.upgrade &&
              /(?:^|,)\s*upgrade\s*(?:,|$)/i.test(req.headers.connection)) {
            let accept;
            try {
              accept = this.shouldUpgradeCallback ? this.shouldUpgradeCallback(req) : this.listenerCount("upgrade");
            } catch (err) {
              done();
              socket.destroy();
              throw err;
            }
            const tcpId = accept && !socket.destroyed && host.httpSrvUpgrade(id);
            if (tcpId) {
              connections.delete(cid);
              socket.parser = null;
              req.upgrade = true;
              if (state.upload) {
                // Hyper still owns the socket through the final body frame.
                // The TCP transport delivers read-ahead as ordinary raw bytes.
                ctx.bindUpgradedSocket(socket, tcpId, head => {
                  socket._connectionId = 0;
                  if (head.length) socket.unshift(head);
                });
                if (!this.emit("upgrade", req, socket, Buffer.alloc(0))) socket.destroy();
                else if (req.readableFlowing === null && !req.listenerCount("readable")) req.resume();
              } else {
                done();
                socket._connectionId = 0;
                ctx.bindUpgradedSocket(socket, tcpId, head => {
                  if (!this.emit("upgrade", req, socket, Buffer.from(head))) socket.destroy();
                });
              }
              return;
            }
          }
          const res = new ServerResponse(req, id, done);
          state.response = res;
          res._server = this;
          if (created.hasSubscribers) created.publish({request:req, response:res});
          if (started.hasSubscribers) started.publish({
            request:req, response:res, server:this, socket:req.socket,
          });
          socket?._attach(res, state.upload);
          if (state.upload && /^100-continue$/i.test(req.headers.expect)) {
            res._expectContinue = true;
            if (this.emit("checkContinue", req, res)) return;
            res.writeContinue();
          }
          this.emit("request", req, res);
        };
        const {headersTimeout,requestTimeout,connectionsCheckingInterval,noDelay,keepAlive,keepAliveInitialDelay} = this;
        const head = incoming?.readableLength ?
          Buffer.concat(incoming.readableBuffer.map(chunk => Buffer.from(chunk))) : undefined;
        const active = listen({port, hostname, clusterToken, incoming, head,
          headersTimeout, requestTimeout, connectionsCheckingInterval,
          noDelay,keepAlive,keepAliveInitialDelay,requireHostHeader:this.requireHostHeader},
          ctx.bindContext ? ctx.bindContext(request) : request, tls, pipe,
          ctx.bindContext ? ctx.bindContext(accept) : accept);
        if (incoming) {
          incoming.server = null;
          ctx.netTransfer.detach(incoming);
          incoming.server = this;
          incoming.readableBuffer.length = incoming.readableLength = 0;
          return this;
        }
        this._server = active;
        this._socketPath = pipe?.path;
        if (this._unref) this._server.unref();
      } catch (e) {
        if (incoming) { incoming.destroy(e); return this; }
        ctx.clusterServers?.get(this)?.release();
        if (pipe && e.syscall === "listen") e = ctx.pipeError(e, pipe.path);
        if (serverListen.error.hasSubscribers) serverListen.error.publish({server:this, error:e});
        proc.nextTick(() => this.emit("error", e));
        return this;
      }
      this.listening = true;
      if (serverListen.asyncEnd.hasSubscribers) serverListen.asyncEnd.publish({server:this});
      if (callback) this.once("listening", callback);
      proc.nextTick(() => { if (this.listening) this.emit("listening"); });
      return this;
    }
    address() {
      if (this._socketPath) return this._socketPath;
      if (!this.listening) return null;
      const { hostname, port } = this._server;
      return { address: hostname, family: hostname.includes(":") ? "IPv6" : "IPv4", port };
    }
    [Symbol.asyncDispose]() { return ctx.disposeServer(this); }
    close(callback) {
      ctx.clusterServers?.get(this)?.release();
      if (!this.listening) {
        if (callback) proc.nextTick(callback, error("ERR_SERVER_NOT_RUNNING", "Server is not running."));
        return this;
      }
      this.listening = false;
      const server = this._server;
      this._server = null;
      this._socketPath = undefined;
      server.stop().then(() => {
        this.emit("close");
        if (callback) callback.call(this);
      });
      return this;
    }
    ref() { this._unref = false; this._server?.ref(); return this; }
    unref() { this._unref = true; this._server?.unref(); return this; }
  }
  function Server(options, listener) {
    return Reflect.construct(ServerImpl, [options, listener], new.target || Server);
  }
  Server.prototype = ServerImpl.prototype;
  Object.defineProperty(Server.prototype, "constructor", {value:Server});
  function createServer(options, listener) { return new Server(options, listener); }
  // @ref LLP 0019.003#5-http-server — the client module supplies the public TLSSocket class.
  ctx.httpsServer = TLSSocket => {
    class SecureSocket extends httpSocket(TLSSocket) {
      constructor(server, id, local, port, peer, peerPort, name, alpn, version) {
        super(server, id, local, port, peer, peerPort);
        this.servername = name;
        this.alpnProtocol = alpn ? "http/1.1" : false;
        this._version = version;
      }
      getProtocol() { return this.destroyed ? null : this._version; }
    }
    return class Server extends ServerImpl {
      constructor(options = {}, listener) {
        if (typeof options === "function") { listener = options; options = {}; }
        super({
          shouldUpgradeCallback:options.shouldUpgradeCallback,
          requestTimeout:options.requestTimeout, headersTimeout:options.headersTimeout,
          connectionsCheckingInterval:options.connectionsCheckingInterval,
          noDelay:options.noDelay, keepAlive:options.keepAlive, keepAliveInitialDelay:options.keepAliveInitialDelay,
          keepAliveTimeout:options.keepAliveTimeout, keepAliveTimeoutBuffer:options.keepAliveTimeoutBuffer,
        }, listener);
        for (const k of Object.keys(options)) {
          if (k !== "cert" && k !== "key" && !serverOptions.includes(k))
            throw error("ERR_NOT_IMPLEMENTED", "Unsupported HTTPS option: " + k);
        }
        const cert = options.cert === undefined ? undefined : Buffer.from(options.cert);
        const key = options.key === undefined ? undefined : Buffer.from(options.key);
        host.httpsCheck(cert, key);
        secure.set(this, {cert, key, Socket:SecureSocket});
      }
      listen(...args) {
        if (!secure.has(this)) throw new TypeError("Invalid HTTPS server receiver");
        return super.listen(...args);
      }
    };
  };
  modules["node:http"] = {
    METHODS, STATUS_CODES, validateHeaderName, validateHeaderValue,
    createServer, Server, IncomingMessage, ServerResponse, OutgoingMessage,
  };
  return id => {
    const socket = connections.get(id);
    if (socket) {
      connections.delete(id);
      socket._connectionId = 0;
      // @ref LLP 0019.003#5-http-server — a disconnect can strand the
      // upload reader waiting for demand after the response has ended.
      // Release the host channel even when no more reads are coming.
      const upload = socket._upload;
      if (upload && !upload.complete) {
        socket._upload = null;
        host.httpSrvRespAbort(upload._uploadId);
        onHttpClientClosed(upload._uploadId);
      }
      if (socket._endingHttp && !socket.destroyed) socket._finished();
      else socket.destroy();
    }
  };
}
