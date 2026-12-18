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
    if (!state.upload && state.response?.req) state.response.req._cancelBody = undefined;
    // Finishing the response does not abort an unread upload. Keep
    // dispatching until EOF so the connection can be reused safely.
    if (!state.upload || state.upload.complete || (state.upload.destroyed && !state.discarding) || state.closed)
      activeReqs.delete(reqId);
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
    return server.onConnection(id, endpoints);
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
    // @ref LLP 0019.003#5-http-server — the transport is already closing.
    // Preserve the reset for readers before response.destroy() tears down
    // the request, without cancelling a pending HTTP error response.
    const req = state.upload || state.response?.req;
    if (req) {
      req._cancelBody = undefined;
      if (!req.destroyed && (!req.complete || !req.readableEnded)) {
        req.destroy(Object.assign(new Error("aborted"), {code:"ECONNRESET"}), true);
      }
      if (state.finished) {
        activeReqs.delete(reqId);
        return;
      }
    }
    if (state.response) {
      state.response.destroy();
      return;
    }
    if (state.upload) return finishReq(reqId, state);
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
      onConnection && options.backlog,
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
      onConnection && options.h2?.settings,
      onConnection && options.h2?.allowHTTP1,
      onConnection && options.h2?.maxSessionMemory,
      onConnection && handle._ctx.httpHeaders.methods.join(" "),
      onConnection && options.ipv6Only,
      onConnection && options.reusePort,
      onConnection && options.fd,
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
      refed: !options.incoming,
      pipe: !!pipe,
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
      ref() { host.httpSrvSetRef(serverId, true); srvState.refed = true; },
      unref() { host.httpSrvSetRef(serverId, false); srvState.refed = false; },
      [Symbol.asyncDispose]() { return api.stop(false); },
    };
    if (onRequest) api.getConnections = () => host.httpSrvConnections(serverId);
    srvState.api = api;
    servers.set(serverId, srvState);
    return api;
  }

  handle._ctx.httpResources = visit => {
    for (const server of servers.values())
      if (!server.stopped) visit(server.pipe ? "PipeWrap" : "TCPServerWrap",server.refed,server.api);
    handle._ctx.httpConnections(visit);
  };
  handle._ctx.httpClientClosed = onHttpClientClosed;
  const onHttpConnectionClosed = installNodeHttp(host, handle._ctx, listen, onHttpClientClosed);
  function serve(options) { return listen(options, null); }
  const ibexNs = Object.freeze({ serve });
  globalThis.Ibex = ibexNs;

  return {
    onHttpConnection: handle._ctx.turn(onHttpConnection),
    onHttpSocketData: handle._ctx.turn((id, bytes) => handle._ctx.httpSocketData(id, bytes)),
    onHttpPeerEnd: handle._ctx.turn(id => handle._ctx.httpPeerEnd(id)),
    // @ref LLP 0019.003#5-http-server — Rust supplies exactly eight
    // arguments. Keep the turn boundary without packing them into an array.
    onHttpRequest(serverId, id, method, url, headers, body, connection, minor) {
      try { onHttpRequest(serverId, id, method, url, headers, body, connection, minor); }
      catch (err) {
        if (!handle._ctx.standalone) throw err;
        handle._ctx.uncaught(err);
      }
    },
    onHttpUpload: handle._ctx.turn(onHttpUpload),
    onHttpClientClosed,
    onHttpParseError: handle._ctx.turn((id,tcp,packet,parsed,reason,reqId) =>
      handle._ctx.httpParseError(id,tcp,packet,parsed,reason,reqId && !activeReqs.has(reqId))),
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
  const {EventEmitter, Buffer, modules, proc} = ctx;
  const {METHODS, STATUS_CODES, validateHeaderName, validateHeaderValue,
    IncomingMessage, ServerResponse, OutgoingMessage, directWrites, forwardWrite} = ctx.httpMessages;
  const {uniqueHeaders,headerCount} = ctx.httpHeaders;
  const {channel, tracingChannel} = modules["node:diagnostics_channel"];
  const serverListen = tracingChannel("net.server.listen");
  const serverSocket = channel("net.server.socket");
  const created = channel("http.server.response.created");
  const started = channel("http.server.request.start");

  const error = (code, message, Type = Error) => Object.assign(new Type(message), { code });

  // Hyper owns the descriptor. Never pass these connection IDs to the TCP operations.
  const connections = new Map();
  const upgrading = new Map();
  function finishReading(socket, count) {
    const id = socket._connectionId;
    if (!id) return;
    upgrading.delete(id);
    socket._httpReadBase += count ?? host.httpSrvBytesRead(id);
    socket._connectionId = 0;
  }
  // @ref LLP 0019.003#5-http-server — an IPC router can pass on the
  // descriptor while handling data. Let the parser proceed only if we
  // still own it when the listener returns.
  ctx.httpSocketId = socket => {
    const id = socket?._connectionId;
    return id && connections.get(id) === socket && !socket.destroyed ? id : 0;
  };
  // @ref LLP 0019.003#5-http-server — Hyper owns wire framing. The
  // socket's HTTPParser identifies the currently active request until
  // its response finishes and the request reader has consumed EOF.
  function releaseParser(socket) {
    socket.off("close", parserClosed);
    const parser = socket.parser;
    socket.parser = null;
    if (!parser) return;
    parser.remove();
    parser.incoming = parser.socket = null;
    parser.free();
  }
  function parserClosed() {
    // A close event can be emitted inside a pipelined request handler.
    // Decline any further requests already queued by the driver.
    this._httpClosed = true;
    releaseParser(this);
  }
  function pendingReply(socket) {
    return (socket._response && !socket._response.writableEnded) ||
      socket._following?.some(res => !res.writableEnded);
  }
  ctx.httpPeerEnd = id => {
    const socket = connections.get(id);
    if (!socket || socket.destroyed) return false;
    const complete = !pendingReply(socket);
    socket._endingHttp = complete;
    socket.writableEnded = socket._eof = true;
    socket.writable = false;
    socket._endRead();
    return complete && !socket.destroyed;
  };
  ctx.httpSocketData = (id, bytes) => {
    const socket = connections.get(id);
    if (!socket || socket.destroyed) return;
    socket._touch();
    try { socket.emit("data", Buffer.from(bytes)); }
    catch (err) { socket.destroy(); throw err; }
    if (!socket.destroyed && connections.has(id)) return !!socket.listenerCount("data");
  };

  // An IPC recipient can emit the prefix synchronously, before the
  // connection event from the HTTP driver. Copy it until we have an id.
  const replays = new WeakMap();
  ctx.isAdoptedHttp = socket => replays.has(socket);
  function stopReplay(socket) {
    const push = replays.get(socket);
    if (push) {
      socket.off("data", push);
      replays.delete(socket);
    }
  }
  function replayInput(socket) {
    let queued = [], length = 0, id;
    function push(bytes) {
      if (socket.destroyed) return;
      if (typeof bytes === "string") bytes = Buffer.from(bytes);
      if (id) {
        if (!host.httpSrvReplay(id, bytes, !!ctx.sharedHttp?.has(socket))) socket.destroy();
      } else if (queued.length < 64 && (length += bytes.byteLength) <= 1024 * 1024) {
        queued.push(Buffer.from(bytes));
      } else socket.destroy();
    }
    EventEmitter.prototype.on.call(socket, "data", push);
    replays.set(socket, push);
    return cid => {
      id = cid;
      for (const bytes of queued) push(bytes);
      queued = null;
    };
  }
  ctx.httpConnections = visit => {
    for (const socket of connections.values())
      if (!socket.destroyed)
        visit(socket.server?._socketPath ? "PipeWrap" : "TCPSocketWrap",socket._refed,socket);
  };
  const secure = new WeakMap();
  ctx.h2Servers = new WeakMap();
  const httpSocket = Base => class HttpSocket extends Base {
    // @ref LLP 0019.003#5-http-server — a TCP socket can enter the HTTP
    // driver with a prefix and return to TCP with read-ahead after upgrade.
    get bytesRead() {
      return this._httpReadBase + (this._connectionId ? host.httpSrvBytesRead(this._connectionId) : 0);
    }
    set bytesRead(value) { this._httpReadBase = value; }
    constructor(server, id, local, port, peer, peerPort) {
      super();
      // The listener applied its defaults at accept. Adopted sockets
      // enter _initHttp directly and keep their own settings.
      this._noDelay = server.noDelay;
      this._keepAlive = server.keepAlive;
      this._keepAliveDelay = Math.floor(server.keepAliveInitialDelay / 1000);
      this._initHttp(server, id, local, port, peer, peerPort);
    }
    _initHttp(server, id, local, port, peer, peerPort) {
      if (Object.hasOwn(this,"bytesRead")) {
        this._httpReadBase = this.bytesRead;
        delete this.bytesRead;
      }
      this.server = server;
      this._connectionId = id;
      // Node's TLS wrapper keeps its own stream thresholds.
      if (!secure.has(server))
        this.readableHighWaterMark = this.writableHighWaterMark = server.highWaterMark;
      this.localAddress = local;
      this.localPort = port;
      this.localFamily = local === undefined ? undefined : local.includes(":") ? "IPv6" : "IPv4";
      this.remoteAddress = peer;
      this.remotePort = peerPort;
      this.remoteFamily = peer === undefined ? undefined : peer.includes(":") ? "IPv6" : "IPv4";
      if (server.timeout) this.setTimeout(server.timeout);
      this._httpTimeout = () => {
        // @ref LLP 0019.003#5-http-server — run every applicable listener in order.
        const requestHandled = this._upload?.emit("timeout", this);
        const responseHandled = this._response?.emit("timeout", this);
        if (!server.emit("timeout", this) && !requestHandled && !responseHandled) this.destroy();
      };
      this.on("timeout", this._httpTimeout);
    }
    // @ref LLP 0019.003#5-http-server — applications can finish pipelined
    // replies out of order. The oldest response owns the socket timer.
    _attach(response, upload) {
      response._requestNumber = this._requests;
      response._transport = this;
      this._upload = upload;
      if (this._response) (this._following ??= []).push(response);
      else {
        this._response = this._httpMessage = response;
        response.socket = this;
      }
    }
    _detach(response) {
      if (this._response !== response) {
        const index = this._following?.indexOf(response);
        if (index >= 0) this._following.splice(index,1);
        return;
      }
      this._response = this._httpMessage = null;
      this.writableNeedDrain = false;
      this.writableLength = 0;
      while (this._following?.length && !this.destroyed) {
        const next = this._response = this._httpMessage = this._following.shift();
        next.socket = this;
        this.bytesWritten += next._waitingBytes || 0;
        next.emit("socket",this);
        if (next._awaitSocket) {
          next._awaitSocket = false;
          next._flushOutput();
          return;
        }
        if (!next._finishPending) return;
        next._complete();
        this._response = this._httpMessage = null;
      }
      const {keepAliveTimeout: ms, keepAliveTimeoutBuffer: buffer} = this.server;
      if (Number.isFinite(ms) && ms > 0)
        armIdle(this, ms + (Number.isFinite(buffer) && buffer >= 0 ? buffer : 1000));
    }
    get pending() { return this.destroyed; }
    setEncoding(encoding) {
      if (this._connectionId) throw error("ERR_HTTP_SOCKET_ENCODING",
        "Changing the socket encoding is not allowed per RFC7230 Section 3.");
      return super.setEncoding(encoding);
    }
    connect() { throw error("ERR_SOCKET_ALREADY_BOUND", "HTTP socket is already connected"); }
    write(...args) {
      if (this._id) return super.write(...args);
      return forwardWrite(this,...args);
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
      if (pendingReply(this)) return this.destroy();
      this._endingHttp = this.writableEnded = true;
      this.writable = false;
      host.httpSrvCloseConnection(this._connectionId, false, true);
      return this;
    }
    uncork() {
      super.uncork();
      if (this._connectionId && !this.writableCorked) this.writableLength = 0;
    }
    _pull() { if (this._id && !this._connectionId) super._pull(); }
    _flush() { if (this._id) super._flush(); }
    _options(delay, keepAlive) {
      if (this._connectionId) {
        host.httpSrvSocketOptions(this._connectionId, delay ? this._noDelay : undefined,
          keepAlive ? this._keepAlive : undefined, this._keepAliveDelay,
          this._keepAliveInterval, this._keepAliveCount);
      } else if (this._id) {
        super._options(delay, keepAlive);
      }
    }
    destroy(err) {
      if (!this.destroyed && this._connectionId) host.httpSrvCloseConnection(this._connectionId);
      return super.destroy(err);
    }
  };
  const HttpSocket = httpSocket(ctx.SocketImpl || EventEmitter);
  // @ref LLP 0019.003#5-http-server — park the keep-alive alarm while
  // dispatching the next request. A busy socket gets one wakeup per idle
  // interval instead of a new timer resource on every response.
  const socketTimeout = HttpSocket.prototype.setTimeout;
  function armIdle(socket, ms) {
    if (socket.destroyed || socket.setTimeout !== socketTimeout || ctx.asyncTracking?.() ||
        !Number.isInteger(ms) || ms > 0x7fffffff ||
        socket._timer && (socket._timer !== socket._idleAlarm || ms !== socket._idleInterval)) {
      socket.setTimeout(ms);
      return;
    }
    socket.timeout = ms;
    socket._idleDeadline = host.hrTimeNs() / 1e6 + ms;
    if (socket._timer) return;
    socket._idleInterval = ms;
    function checkIdle() {
      if (socket.destroyed || socket._timer !== socket._idleAlarm) return;
      socket._timer = socket._idleAlarm = undefined;
      if (!socket._idleDeadline) return;
      const left = Math.ceil(socket._idleDeadline - host.hrTimeNs() / 1e6);
      if (left > 0) socket._timer = socket._idleAlarm = setTimeout(checkIdle, left).unref();
      else socket.emit("timeout");
    }
    socket._timer = socket._idleAlarm = setTimeout(checkIdle, ms).unref();
  }
  directWrites.add(HttpSocket.prototype.write);

  // @ref LLP 0019.003#5-http-server — a parser error ends HTTP ownership.
  // A clientError listener can still write a reply on the original socket.
  function errorResponse(overflow) {
    const status = overflow ? "431 Request Header Fields Too Large" : "400 Bad Request";
    return "HTTP/1.1 " + status + "\r\nConnection: close\r\n\r\n";
  }
  ctx.httpParseError = (id, tcp, packet, parsed, reason, sent) => {
    const socket = connections.get(id);
    if (!socket || socket.destroyed) return false;
    const server = socket.server;
    // The HTTP server still owns socket errors while clientError runs.
    // A handler can write its own reply and immediately destroy(err).
    socket.once("error",() => {});
    let failure;
    const overflow = reason === "Header overflow";
    function report(raw, offset) {
      const code = overflow ? "HPE_HEADER_OVERFLOW" : "HPE_INVALID_METHOD";
      const err = Object.assign(error(code,"Parse Error: " + reason), {
        bytesParsed:offset, reason, rawPacket:Buffer.from(raw),
      });
      failure = err;
      return server.emit("clientError",err,socket);
    }
    if (sent || socket._response?._headerSent) {
      const handled = report(packet,parsed);
      if (sent) socket.end();
      else socket.destroy(handled ? undefined : failure);
      return false;
    }
    // Stop a pending pipe from committing a normal response on EOF.
    // The existing transport close notification tears down the response.
    if (socket._response) socket._response._blocked = true;
    stopReplay(socket);
    connections.delete(id);
    socket.off("timeout",socket._httpTimeout);
    finishReading(socket);
    releaseParser(socket);
    ctx.bindUpgradedSocket(socket,tcp,() => {
      if (socket.destroyed) return;
      // An adopted socket may have several separately unshifted chunks.
      // Node feeds each to the parser, even after the first error.
      let handled = false, start = 0;
      for (const length of socket._httpPrefixLengths || []) {
        if (start >= packet.length) break;
        const end = start + length;
        if (end > parsed) handled = report(packet.subarray(start,end), Math.max(0,parsed-start));
        start = end;
      }
      if (start < packet.length) handled = report(packet.subarray(start),Math.max(0,parsed-start));
      socket._httpPrefixLengths = undefined;
      if (!handled) {
        if (!socket.destroyed) socket.end(errorResponse(overflow),() => socket.destroy(failure));
      } else if (!socket.destroyed) {
        // A listener can leave the failed parser open for more data.
        socket.on("data",chunk => {
          if (!socket.writableEnded && !report(chunk,0)) socket.destroy(failure);
        });
      }
    });
    return true;
  };

  function cancelRequest() { this.socket?.destroy(); }
  function waitForEof() {}
  // @ref LLP 0019.003#5-http-server — an end listener's tick observes
  // destroyed before closed. Stream teardown queues close after this tick.
  function destroyEmpty(err, done) {
    if (!err && this.readableEnded) proc.nextTick(done);
    else done(err);
  }
  function detachRequest() {
    this.socket = null;
    this._cancelBody = undefined;
  }

  // @ref LLP 0019.003#5-http-server — each _read permits one more Hyper
  // frame. Pausing or reaching the high water mark stops the next pull.
  function startUpload(req, state, id) {
    state.upload = req;
    req._uploadId = id;
    const receive = part => {
      if ((state.discarding || req._dumped) && !Array.isArray(part)) {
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
      } else if (!req.push(Buffer.from(part.buffer, part.byteOffset, part.byteLength)) &&
          !req.destroyed && !req.upgrade && req.socket && !req.socket.isPaused()) {
        state.paused = true;
        req.socket.pause();
      }
    };
    // Network callbacks inherit the server's context. A reader requesting
    // the next frame from inside middleware must not rebind the socket.
    state.receive = ctx.bindContext(receive);
    req._read = () => {
      if (state.paused) {
        state.paused = false;
        req.socket?.resume();
      }
      host.httpSrvRead(id);
    };
    req._cancelBody = cancelRequest;
    // @ref LLP 0019.003#5-http-server — stream.destroy(req) detaches
    // the input while leaving the socket available for the response.
    req._detachUpload = () => {
      if (req.complete || state.closed) return;
      state.discarding = true;
      if (req.socket?._upload === req) req.socket._upload = null;
      if (state.paused) req.socket?.resume();
      detachRequest.call(req);
      if (!req._reading) host.httpSrvRead(id);
    };
  }

  function timeoutOption(options, key, fallback) {
    const value = options?.[key];
    if (value === undefined) return fallback;
    if (typeof value !== "number")
      throw error("ERR_INVALID_ARG_TYPE", `The "${key}" argument must be of type number`, TypeError);
    if (!Number.isSafeInteger(value) || value < 0)
      throw error("ERR_OUT_OF_RANGE", `The value of "${key}" must be a non-negative safe integer`, RangeError);
    return value;
  }
  const serverOptions = ["IncomingMessage", "ServerResponse", "highWaterMark", "maxHeaderSize", "optimizeEmptyRequests",
    "rejectNonStandardBodyWrites","requireHostHeader","joinDuplicateHeaders","uniqueHeaders","shouldUpgradeCallback", "keepAliveTimeout", "keepAliveTimeoutBuffer",
    "headersTimeout", "requestTimeout", "connectionsCheckingInterval", "noDelay", "keepAlive", "keepAliveInitialDelay"];
  // Hosts without tcpListen install just the node:net address utilities.
  const NetServer = modules["node:net"].Server ?? EventEmitter;
  let DuplexParser;

  function dispatchRequest(server, req, res, upload, parser) {
    if (created.hasSubscribers) created.publish({request:req, response:res});
    if (started.hasSubscribers) started.publish({
      request:req, response:res, server, socket:req.socket,
    });
    if (parser) parser.attach(res);
    else req.socket?._attach(res, upload);
    if (req.httpVersionMinor === 1 && req.headers.expect !== undefined) {
      if (/(?:^|\W)100-continue(?:$|\W)/i.test(req.headers.expect)) {
        res._expectContinue = true;
        if (server.emit("checkContinue", req, res)) return;
        res.writeContinue();
      } else {
        if (!server.emit("checkExpectation", req, res)) {
          res.writeHead(417);
          res.end();
        }
        return;
      }
    }
    server.emit("request", req, res);
  }

  // @ref LLP 0019.003#5-http-server — only JS-supplied Duplex streams
  // enter here. A native Socket always stays on the listener's driver.
  function duplexParser(WireParser) {
    return class extends WireParser {
      constructor(server, socket) {
        super();
        this.server = server;
        this.socket = socket;
        this.headerCount = headerCount(server);
        this.headerSize = server.maxHeaderSize || modules["node:http"].maxHeaderSize;
        this.state = "head";
        this.pending = [];
        this.requests = 0;
        socket.server = server;
        socket.parser = this;
        this.onData = chunk => {
          if (this.state === "done") return;
          const data = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
          this.buffer = this.buffer?.length ? Buffer.concat([this.buffer,data]) : data;
          this.consume();
        };
        this.onEnd = () => {
          this.eof = true;
          this.consume();
        };
        this.onError = err => {
          if (!server.emit("clientError",err,socket)) socket.destroy();
        };
        this.onClose = () => {
          this.detach();
          if (!this.incoming && !this.pending.length) return;
          const err = socket.errored || error("ECONNRESET","aborted");
          this.incoming?.destroy(err,true);
          for (const res of this.pending) {
            if (!res.req.readableEnded) res.req.destroy(err,true);
            if (!res.destroyed) res.destroy(err);
          }
          this.pending.length = 0;
        };
        socket.on("error",this.onError).on("close",this.onClose)
          .on("end",this.onEnd).on("data",this.onData);
      }
      detach() {
        this.state = "done";
        this.buffer = null;
        this.socket.parser = null;
        this.socket.off("data",this.onData).off("end",this.onEnd)
          .off("close",this.onClose).off("error",this.onError);
      }
      fail(err) {
        this.state = "done";
        this.buffer = null;
        const socket = this.socket;
        socket.pause();
        if (this.server.emit("clientError",err,socket)) return;
        if (this.pending.length || socket.writableEnded) socket.destroy();
        else socket.end(errorResponse(err.code === "HPE_HEADER_OVERFLOW"), () => socket.destroy());
      }
      // Hold at most sixteen outstanding responses. Never pause in the
      // middle of an upload just because its response took the last slot.
      stopped() {
        return this.socket.destroyed || this.state === "head" &&
          (this.pending.length >= 16 || this.lastRequest);
      }
      consume() {
        if (this.running || this.blocked || this.stopped() || this.state === "done") return;
        this.running = true;
        try { this.pump(); }
        finally { this.running = false; }
        if (this.state === "done" || this.socket.destroyed) return;
        if (!this.buffer?.length) this.buffer = null;
        if (this.blocked || this.stopped()) this.socket.pause();
        else if (!this.eof) this.socket.resume();
        else if (this.state !== "head" || this.buffer?.length)
          this.fail(error("HPE_INVALID_EOF_STATE","Parse Error: Invalid EOF state"));
        else if (!this.pending.length) this.socket.end();
      }
      pauseBody() { this.socket.pause(); }
      body(bytes) { return this.incoming._dumped || this.incoming.push(bytes); }
      complete() {
        const req = this.incoming;
        this.incoming = null;
        this.state = "head";
        req.complete = true;
        req._cancelBody = req._detachUpload = undefined;
        if (!req.destroyed) req.push(null);
      }
      head(trailers) {
        const fields = this.fields(trailers,this.headerSize,true);
        if (!fields) return false;
        if (trailers) {
          this.incoming._addHeaderLines(fields.slice(4),true);
          this.complete();
          return true;
        }
        if (!METHODS.includes(fields[2])) return this.fail(error("HPE_INVALID_METHOD","Parse Error: Invalid method"));
        if (!this.frame(fields,true,false)) return false;
        const {server,socket} = this;
        const req = new server._IncomingMessage(socket);
        req.method = fields[2];
        req.url = fields[3];
        req.httpVersion = fields[1];
        req.httpVersionMajor = 1;
        req.httpVersionMinor = +fields[1][2];
        req.joinDuplicateHeaders = server.joinDuplicateHeaders;
        req._addHeaderLines(fields.slice(4));
        if (this.upgrade && (req.method === "CONNECT" ||
            (server.shouldUpgradeCallback ? server.shouldUpgradeCallback(req) : server.listenerCount("upgrade")))) {
          const head = this.buffer;
          this.detach();
          req.upgrade = true;
          if (!server.emit(req.method === "CONNECT" ? "connect" : "upgrade",req,socket,head)) socket.destroy();
          return false;
        }
        this.incoming = req;
        this.lastRequest = !this.keepAlive;
        req._cancelBody = cancelRequest;
        req._read = () => {
          if (this.incoming !== req || !this.blocked) return;
          this.blocked = false;
          proc.nextTick(() => this.consume());
        };
        req._detachUpload = () => {
          req._dumped = true;
          detachRequest.call(req);
          req._read();
        };
        const res = server._responseFor(req);
        if (req.httpVersionMinor && server.requireHostHeader && !req.headers.host) {
          this.attach(res);
          res.writeHead(400,{Connection:"close"});
          res.end();
          this.lastRequest = true;
        } else if (server.maxRequestsPerSocket > 0 && this.requests >= server.maxRequestsPerSocket) {
          this.attach(res);
          server.emit("dropRequest",req,socket);
          res.writeHead(503);
          res.end();
        } else dispatchRequest(server,req,res,undefined,this);
        if (this.state === "fixed" && !this.remaining) this.complete();
        return true;
      }
      attach(res) {
        res._requestNumber = ++this.requests;
        this.pending.push(res);
        res.once("finish",() => {
          res.detachSocket(this.socket);
          this.pending.shift();
          proc.nextTick(() => {
            if (res.closed) return;
            res.destroyed = res.closed = true;
            res.emit("close");
          });
          if (res._closeAfterReply) {
            this.state = "done";
            this.buffer = null;
            this.socket.end();
            // A Duplex may finish its last write only once its peer
            // consumes EOF. Release the pause taken at the last head.
            this.socket.resume();
          } else {
            this.pending[0]?.assignSocket(this.socket);
            this.consume();
          }
        });
        if (this.pending.length === 1) res.assignSocket(this.socket);
      }
    };
  }

  class ServerImpl extends NetServer {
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
      super({allowHalfOpen:true});
      ServerImpl.initialize.call(this, options, listener);
    }
    static initialize(options, listener) {
      if (typeof options === "function") { listener = options; options = undefined; }
      else if (options) {
        if (Object.keys(options).some(k => !serverOptions.includes(k) && options[k] !== undefined))
          throw error("ERR_NOT_IMPLEMENTED", "Unsupported HTTP server option");
        if (options.shouldUpgradeCallback !== undefined && typeof options.shouldUpgradeCallback !== "function")
          throw new TypeError("shouldUpgradeCallback must be a function");
        this.shouldUpgradeCallback = options.shouldUpgradeCallback;
        for (const key of ["requireHostHeader","joinDuplicateHeaders","rejectNonStandardBodyWrites","optimizeEmptyRequests"]) {
          if (options[key] !== undefined && typeof options[key] !== "boolean")
            throw ctx.argumentTypeError("options."+key,"boolean",options[key]);
        }
      }
      // @ref LLP 0019.003#5-http-server — constructors belong to this
      // listener. A framework subclass need only pass req to super().
      this._IncomingMessage = options?.IncomingMessage || IncomingMessage;
      this._ServerResponse = options?.ServerResponse || ServerResponse;
      const mark = options?.highWaterMark;
      if (mark !== undefined && typeof mark !== "number")
        throw ctx.argumentTypeError("options.highWaterMark","number",mark);
      this.highWaterMark = mark >= 0 ? mark : modules["node:stream"].getDefaultHighWaterMark(false);
      this.rejectNonStandardBodyWrites = options?.rejectNonStandardBodyWrites;
      this.requireHostHeader = options?.requireHostHeader !== false;
      this._optimizeEmptyRequests = options?.optimizeEmptyRequests === true;
      this.joinDuplicateHeaders = options?.joinDuplicateHeaders;
      this._uniqueHeaders = uniqueHeaders(options?.uniqueHeaders);
      this.listening = false;
      this.timeout = 0;
      this.maxRequestsPerSocket = 0;
      this.maxHeadersCount = null;
      this.maxHeaderSize = timeoutOption(options,"maxHeaderSize",undefined);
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
    _disconnected(socket) {
      connections.delete(socket._connectionId);
      finishReading(socket);
    }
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
    listen(...args) { return ctx.listenServer(this, "http", args); }
    // @ref LLP 0019.003#5-http-server — a worker can hand an accepted
    // socket to an HTTP server without opening another listening port.
    emit(name, ...args) {
      const socket = args[0];
      if (name === "connection" && ctx.HttpWireParser && ctx.SocketImpl && !secure.has(this) &&
          !(socket instanceof ctx.SocketImpl) && socket instanceof modules["node:stream"].Duplex &&
          !socket.destroyed && !socket.parser) {
        DuplexParser ??= duplexParser(ctx.HttpWireParser);
        new DuplexParser(this, socket);
        super.emit(name, ...args);
        return true;
      }
      if (name !== "connection" || !ctx.SocketImpl || !(socket instanceof ctx.SocketImpl) ||
          !socket._id || socket._connectionId || socket.encrypted || secure.has(this))
        return super.emit(name, ...args);
      const owner = socket.server;
      if (owner && owner !== this) socket.once("close", () => owner._disconnected(socket));
      socket.server = this;
      super.emit(name, ...args);
      if (!socket.destroyed && socket._id)
        this._listen({port:socket.localPort ?? 0, hostname:socket.localAddress, incoming:socket});
      return true;
    }
    _listen(opts, failure) {
      const {port, hostname, pipe, clusterToken, incoming, backlog, ipv6Only, reusePort} = opts;
      let active;
      try {
        if (failure) throw failure;
        const tls = secure.get(this);
        let replay;
        const accept = (cid, endpoints) => {
          const count = headerCount(this), size = this.maxHeaderSize || 16384;
          const Socket = tls ? tls.Socket : HttpSocket;
          if (incoming?.destroyed) { host.httpSrvCloseConnection(cid); return; }
          const socket = incoming || new Socket(this, cid, ...endpoints);
          if (incoming) {
            Object.setPrototypeOf(socket, Socket.prototype);
            socket._initHttp(this, cid, ...endpoints);
          }
          connections.set(cid, socket);
          if (replay) replay(cid);
          const Parser = !endpoints[7] && modules["node:_http_common"]?.HTTPParser;
          if (Parser) {
            const parser = socket.parser = new Parser();
            parser.initialize(Parser.REQUEST, socket, size);
            parser.socket = socket;
            parser.incoming = null;
            parser.maxHeaderPairs = count * 2;
            parser.joinDuplicateHeaders = this.joinDuplicateHeaders;
            socket.once("close", parserClosed);
          }
          if (!incoming) this.emit("connection", socket);
          if (serverSocket.hasSubscribers) serverSocket.publish({socket});
          const h2 = endpoints[7];
          if (h2 && tls) socket.alpnProtocol = "h2";
          if (tls && !socket.destroyed) this.emit("secureConnection", socket);
          if (h2 && !socket.destroyed) ctx.h2Session(socket);
          if (socket.destroyed) return null;
          const observe = !incoming && !!socket.listenerCount("data");
          return count === 1000 && size === 16384 ? observe : {count,size,observe};
        };
        const request = (id, method, url, pairs, body, state, done, cid, minor) => {
          const socket = connections.get(cid);
          if (cid && (!socket || socket.destroyed || socket._httpClosed)) {
            host.httpSrvRespAbort(id);
            done();
            return;
          }
          if (socket) {
            // Reset an idle keep-alive timer, but preserve the active
            // response's timeout when more requests arrive behind it.
            if (socket._requests && !socket._response) {
              if (this.timeout === 0 && socket._timer && socket._timer === socket._idleAlarm &&
                  socket.setTimeout === socketTimeout) {
                socket.timeout = socket._idleDeadline = 0;
              } else socket.setTimeout(this.timeout);
            } else socket._touch();
            socket._requests = (socket._requests || 0) + 1;
            socket._httpPrefixLengths = undefined;
          }
          const req = new this._IncomingMessage(socket || null);
          if (socket?.parser) socket.parser.incoming = req;
          req.httpVersionMajor = 1;
          req.httpVersionMinor = minor;
          req.httpVersion = "1." + minor;
          req.method = method;
          const tunnel = method === "CONNECT";
          req.url = url;
          req.joinDuplicateHeaders = this.joinDuplicateHeaders;
          req._addHeaderLines(pairs);
          if (body === undefined) startUpload(req, state, id);
          else if (this._optimizeEmptyRequests && !body?.length && !tunnel &&
              !req.headers.upgrade && req.headers["content-length"] === undefined &&
              req.headers["transfer-encoding"] === undefined) {
            // @ref LLP 0019.003#5-http-server — skip the empty stream's
            // end and close events without cancelling the connection.
            req._optimizedEmpty = req._dumped = req._eof = req._ended = req.readableEnded = true;
            req._closeEmitted = req.closed = req.destroyed = true;
            req.readable = false;
            proc.nextTick(() => { req.complete = true; });
          } else if (!body?.length && !tunnel && !req.headers.upgrade) {
            // The parser completes an empty message after dispatch.
            // A synchronous read(0) during dispatch only requests input.
            req._read = waitForEof;
            req._destroy ??= destroyEmpty;
            proc.nextTick(() => {
              req.complete = true;
              if (!req.destroyed) req.push(null);
            });
          } else {
            req.complete = true;
            if (body?.length) req.push(Buffer.from(body));
            req.push(null);
          }
          // No more application dispatch on an exhausted connection.
          // A pipelined request still gets a response in wire order.
          if (socket && (socket._exhausted || this.maxRequestsPerSocket > 0 &&
              socket._requests > this.maxRequestsPerSocket)) {
            const res = state.response = this._responseFor(req, id, done);
            socket._attach(res, state.upload);
            this.emit("dropRequest", req, socket);
            // Read the rejected upload under the same body budget and
            // deadline before allowing a subsequent pipelined request.
            const reject = () => {
              if (res.destroyed) return;
              res.writeHead(503);
              res.end();
            };
            if (!state.upload || req.complete || req._dumped) reject();
            else {
              req.once("end", reject);
              req.resume();
            }
            return;
          }
          if (socket && !socket.destroyed && (tunnel || req.headers.upgrade &&
              /(?:^|,)\s*upgrade\s*(?:,|$)/i.test(req.headers.connection))) {
            const event = tunnel ? "connect" : "upgrade";
            let accept;
            try {
              accept = tunnel || (this.shouldUpgradeCallback ? this.shouldUpgradeCallback(req) : this.listenerCount("upgrade"));
            } catch (err) {
              done();
              socket.destroy();
              throw err;
            }
            const tcpId = accept && !socket.destroyed && host.httpSrvUpgrade(id);
            if (tcpId) {
              stopReplay(socket);
              connections.delete(cid);
              socket.off("timeout", socket._httpTimeout);
              socket._httpTimeout = null;
              socket.allowHalfOpen = true;
              releaseParser(socket);
              req.upgrade = true;
              upgrading.set(cid, socket);
              if (state.upload) {
                // Hyper still owns the socket through the final body frame.
                // The TCP transport delivers read-ahead as ordinary raw bytes.
                ctx.bindUpgradedSocket(socket, tcpId, head => {
                  finishReading(socket);
                  if (head.length) socket.unshift(head);
                });
                if (!this.emit(event, req, socket, Buffer.alloc(0))) socket.destroy();
                else if (req.readableFlowing === null && !req.listenerCount("readable")) req.resume();
              } else {
                done();
                ctx.bindUpgradedSocket(socket, tcpId, head => {
                  finishReading(socket);
                  if (!this.emit(event, req, socket, Buffer.from(head))) socket.destroy();
                });
              }
              return;
            }
          }
          if (tunnel) {
            socket?.destroy();
            done();
            return;
          }
          const res = state.response = this._responseFor(req, id, done);
          dispatchRequest(this, req, res, state.upload);
          // @ref LLP 0019.003#5-http-server — fill at most the normal
          // readable window while a handler waits before consuming a body.
          if (state.upload && !res.writableEnded && !req.headers.expect && !req.readableFlowing &&
              !req._consuming && req.readableHighWaterMark > 0) req._requestRead();
        };
        const {headersTimeout,requestTimeout,connectionsCheckingInterval,noDelay,keepAlive,keepAliveInitialDelay} = this;
        const head = incoming?.readableLength ?
          Buffer.concat(incoming.readableBuffer.map(chunk => Buffer.from(chunk))) : undefined;
        active = listen({port, hostname, clusterToken, incoming, head, fd:opts.fd, h2:ctx.h2Servers.get(this),
          backlog, ipv6Only, reusePort,
          headersTimeout, requestTimeout, connectionsCheckingInterval,
          noDelay,keepAlive,keepAliveInitialDelay,requireHostHeader:this.requireHostHeader},
          ctx.bindContext ? ctx.bindContext(request) : request, tls, pipe,
          ctx.bindContext ? ctx.bindContext(accept) : accept);
        if (incoming) {
          if (incoming.readableBuffer.length > 1)
            incoming._httpPrefixLengths = incoming.readableBuffer.map(chunk => chunk.length);
          incoming.server = null;
          ctx.netTransfer.detach(incoming);
          incoming.server = this;
          incoming.readableBuffer.length = incoming.readableLength = 0;
          replay = replayInput(incoming);
          return this;
        }
        this._server = active;
        this._socketPath = pipe?.path;
        if (this._unref) this._server.unref();
      } catch (e) {
        if (incoming) { incoming.destroy(e); return this; }
        return ctx.listenError(this, e, opts);
      }
      this.listening = true;
      if (serverListen.asyncEnd.hasSubscribers) serverListen.asyncEnd.publish({server:this});
      proc.nextTick(() => { if (this._server === active) this.emit("listening"); });
      return this;
    }
    _responseFor(req, id, done) {
      // A bodyless request is complete on the wire, but its reader
      // can still be destroyed before the response is sent.
      if (id !== undefined && req._uploadId === undefined) {
        req._cancelBody = cancelRequest;
        req._detachUpload = detachRequest;
      }
      const mark = req.socket?.writableHighWaterMark ?? this.highWaterMark;
      const res = new this._ServerResponse(req, {
        highWaterMark:mark,
        rejectNonStandardBodyWrites:this.rejectNonStandardBodyWrites,
      });
      res._server = this;
      res._id = id;
      res._done = done;
      res._waitForClose = id !== undefined;
      res.writableHighWaterMark = mark;
      return res;
    }
    address() {
      if (this._socketPath) return this._socketPath;
      if (!this.listening) return null;
      const { hostname, port } = this._server;
      if (hostname === undefined) return null;
      return { address: hostname, family: hostname.includes(":") ? "IPv6" : "IPv4", port };
    }
    [Symbol.asyncDispose]() { return ctx.disposeServer(this); }
    close(callback) {
      const pending = ctx.stopListening(this);
      if (!this.listening) {
        if (pending) proc.nextTick(() => this.emit("close"));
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
    // @ref LLP 0019.003#5-http-server — initialize the same object for
    // http.Server.call(this, ...) as for a class extending http.Server.
    if (!new.target && this instanceof Server) {
      NetServer.call(this, {allowHalfOpen:true});
      ServerImpl.initialize.call(this, options, listener);
      return;
    }
    return Reflect.construct(ServerImpl, [options, listener], new.target || Server);
  }
  Object.setPrototypeOf(Server, NetServer);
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
    directWrites.add(SecureSocket.prototype.write);
    return class Server extends ServerImpl {
      constructor(options = {}, listener) {
        if (typeof options === "function") { listener = options; options = {}; }
        const {cert:certificate, key:privateKey, requestCert, enableTrace, ...httpOptions} = options;
        if (requestCert || enableTrace)
          throw error("ERR_NOT_IMPLEMENTED","Client certificate requests and TLS tracing are unavailable");
        const single = value => {
          if (!Array.isArray(value)) return value;
          if (value.length !== 1)
            throw error("ERR_NOT_IMPLEMENTED","Expected one TLS identity");
          return value[0];
        };
        super(httpOptions, listener);
        const cert = certificate === undefined ? undefined : Buffer.from(single(certificate));
        const key = privateKey === undefined ? undefined : Buffer.from(single(privateKey));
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
  return (id,bytesRead) => {
    const pending = upgrading.get(id);
    if (pending) finishReading(pending,bytesRead);
    const socket = connections.get(id);
    if (socket) {
      stopReplay(socket);
      connections.delete(id);
      finishReading(socket,bytesRead);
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
