// @ref LLP 0019.003#53-http2-client — one JS duplex per independent protocol stream.
export function init(host, handle) {
  // Keep automatic HTTP dates independent of application clock hooks.
  const utcString = globalThis.Date.prototype.toUTCString;
  const {URL, Date} = globalThis;
  const {modules, proc, EventEmitter, Buffer, Writable, bindContext, tlsForSession} = handle._ctx;
  const {Duplex} = modules["node:stream"];
  const http = modules["node:http"];
  const sensitiveHeaders = Symbol("nodejs.http2.sensitiveHeaders");
  const error = (code, message, Type = Error) => Object.assign(new Type(message), {code});
  const invalid = (name, value, Type = RangeError) =>
    error("ERR_HTTP2_INVALID_SETTING_VALUE", 'Invalid value for setting "' + name + '": ' + value, Type);
  const settings = [
    [1, "headerTableSize", 4096],
    [2, "enablePush", true],
    [3, "maxConcurrentStreams", 0xffffffff],
    [4, "initialWindowSize", 65535],
    [5, "maxFrameSize", 16384],
    [6, "maxHeaderListSize", 65535],
    [8, "enableConnectProtocol", false],
  ];
  function getDefaultSettings() {
    const result = Object.create(null);
    for (const [, key, value] of settings) result[key] = value;
    result.maxHeaderSize = result.maxHeaderListSize;
    return result;
  }
  function checkSetting(id, key, value) {
    if (id === 2 || id === 8) {
      if (typeof value !== "boolean") throw invalid(key, value, TypeError);
    } else if (!Number.isInteger(value) || value < 0 || value > 0xffffffff ||
        (id === 4 && value > 0x7fffffff) || (id === 5 && (value < 16384 || value > 16777215))) {
      throw invalid(key, value);
    }
  }
  function getPackedSettings(options = {}) {
    if (!options || typeof options !== "object") throw error("ERR_INVALID_ARG_TYPE", "Expected settings object", TypeError);
    const bytes = [];
    function append(id, value) {
      bytes.push(id >>> 8, id & 255, value >>> 24, (value >>> 16) & 255, (value >>> 8) & 255, value & 255);
    }
    for (const [id, name] of settings) {
      const key = id === 6 && options.maxHeaderSize !== undefined ? "maxHeaderSize" : name;
      const value = options[key];
      if (value === undefined) continue;
      checkSetting(id, key, value);
      append(id, value);
    }
    const custom = options.customSettings;
    if (custom != null) {
      const keys = Object.keys(custom);
      if (keys.length > 10) throw error("ERR_HTTP2_TOO_MANY_CUSTOM_SETTINGS", "At most ten custom settings are allowed");
      for (const key of keys) {
        const id = Number(key);
        if (!Number.isInteger(id) || id <= 0 || id > 65535 || settings.some(s => s[0] === id))
          throw invalid("customSettings:id", id);
        checkSetting(id, key, custom[key]);
        append(id, custom[key]);
      }
    }
    return Buffer.from(bytes);
  }
  function getUnpackedSettings(buf, options = {}) {
    if (!ArrayBuffer.isView(buf) || buf instanceof DataView) {
      const received = buf == null ? String(buf) : typeof buf === "object" ? "an instance of " + buf.constructor?.name
        : "type " + typeof buf + " (" + (typeof buf === "string" ? "'" + buf + "'" : String(buf)) + ")";
      throw error("ERR_INVALID_ARG_TYPE", 'The "buf" argument must be an instance of Buffer or TypedArray. Received ' + received, TypeError);
    }
    const data = buf instanceof Uint8Array ? buf : Uint8Array.from(buf);
    if (data.length % 6) throw error("ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH", "Packed settings length must be a multiple of six", RangeError);
    const result = {};
    for (let i = 0; i < data.length; i += 6) {
      const id = data[i] * 256 + data[i+1];
      const item = settings.find(x => x[0] === id);
      let n = ((data[i+2]*256 + data[i+3])*256 + data[i+4])*256 + data[i+5];
      if (!item) { (result.customSettings ||= {})[id] = n; continue; }
      const key = item[1];
      if (id === 2 || id === 8) n = n !== 0;
      if (options.validate) checkSetting(id, key, n);
      result[key] = n;
      if (id === 6) result.maxHeaderSize = n;
    }
    return result;
  }
  const resetNames = ("NO_ERROR PROTOCOL_ERROR INTERNAL_ERROR FLOW_CONTROL_ERROR SETTINGS_TIMEOUT STREAM_CLOSED FRAME_SIZE_ERROR " +
      "REFUSED_STREAM CANCEL COMPRESSION_ERROR CONNECT_ERROR ENHANCE_YOUR_CALM INADEQUATE_SECURITY HTTP_1_1_REQUIRED").split(" ");
  function makeConstants() {
    const c = {
      NGHTTP2_ERR_FRAME_SIZE_ERROR:-522, NGHTTP2_SESSION_SERVER:0, NGHTTP2_SESSION_CLIENT:1,
      NGHTTP2_FLAG_NONE:0, NGHTTP2_FLAG_END_STREAM:1, NGHTTP2_FLAG_END_HEADERS:4,
      NGHTTP2_FLAG_ACK:1, NGHTTP2_FLAG_PADDED:8, NGHTTP2_FLAG_PRIORITY:32,
      MAX_MAX_FRAME_SIZE:16777215, MIN_MAX_FRAME_SIZE:16384, MAX_INITIAL_WINDOW_SIZE:2147483647,
      PADDING_STRATEGY_NONE:0, PADDING_STRATEGY_ALIGNED:1, PADDING_STRATEGY_MAX:2,
      PADDING_STRATEGY_CALLBACK:1, NGHTTP2_DEFAULT_WEIGHT:16,
    };
    const label = s => s.replace(/[^a-zA-Z0-9]+/g, "_").toUpperCase();
    for (const [id, key, value] of settings) {
      const name = key.replace(/[A-Z]/g, x => "_" + x).toUpperCase();
      c["DEFAULT_SETTINGS_" + name] = Number(value);
      c["NGHTTP2_SETTINGS_" + name] = id;
    }
    const states = "IDLE OPEN RESERVED_LOCAL RESERVED_REMOTE HALF_CLOSED_LOCAL HALF_CLOSED_REMOTE CLOSED".split(" ");
    states.forEach((key, i) => { c["NGHTTP2_STREAM_STATE_" + key] = i + 1; });
    resetNames.forEach((key, i) => { c["NGHTTP2_" + key] = i; });
    const headers = (":status :method :authority :scheme :path :protocol accept-encoding accept-language accept-ranges accept " +
      "access-control-allow-credentials access-control-allow-headers access-control-allow-methods access-control-allow-origin " +
      "access-control-expose-headers access-control-request-headers access-control-request-method age authorization cache-control " +
      "connection content-disposition content-encoding content-length content-type cookie date etag forwarded host if-modified-since " +
      "if-none-match if-range last-modified link location range referer server set-cookie strict-transport-security transfer-encoding " +
      "te upgrade-insecure-requests upgrade user-agent vary x-content-type-options x-frame-options keep-alive proxy-connection " +
      "x-xss-protection alt-svc content-security-policy early-data expect-ct origin purpose timing-allow-origin x-forwarded-for priority " +
      "accept-charset access-control-max-age allow content-language content-location content-md5 content-range dnt expect expires " +
      "from if-match if-unmodified-since max-forwards prefer proxy-authenticate proxy-authorization refresh retry-after trailer tk " +
      "via warning www-authenticate http2-settings").split(" ");
    for (const key of headers) c["HTTP2_HEADER_" + label(key.replace(/^:/, ""))] = key;
    const methods = ("ACL BASELINE-CONTROL BIND CHECKIN CHECKOUT CONNECT COPY DELETE GET HEAD LABEL LINK LOCK MERGE MKACTIVITY " +
      "MKCALENDAR MKCOL MKREDIRECTREF MKWORKSPACE MOVE OPTIONS ORDERPATCH PATCH POST PRI PROPFIND PROPPATCH PUT REBIND REPORT " +
      "SEARCH TRACE UNBIND UNCHECKOUT UNLINK UNLOCK UPDATE UPDATEREDIRECTREF VERSION-CONTROL").split(" ");
    for (const method of methods) c["HTTP2_METHOD_" + label(method)] = method;
    for (const status of Object.keys(http.STATUS_CODES)) {
      const name = status === "418" ? "TEAPOT" : label(http.STATUS_CODES[status]);
      c["HTTP_STATUS_" + name] = Number(status);
    }
    return c;
  }

  const active = new Map();
  function register(target, id) {
    target._id = id;
    if (target.session) target.session._streams.add(target);
    active.set(id, bindContext((kind, value) => target._event(kind, value)));
  }
  handle.onHttp2 = (id, kind, value) => kind === "incoming" ? incoming(id,value) : active.get(id)?.(kind, value);
  function failure(info) {
    const errno = Number(info[2]);
    const message = info[0] === "ERR_HTTP2_STREAM_ERROR" && resetNames[errno]
      ? "Stream closed with error code NGHTTP2_" + resetNames[errno] : info[1];
    return Object.assign(error(info[0],message),{errno});
  }
  function fields(pairs) {
    const headers = Object.create(null);
    for (let i = 0; i < pairs.length; i += 2) {
      const key = pairs[i], value = pairs[i + 1];
      if (key === ":status") headers[key] = Number(value);
      else if (key === "set-cookie") (headers[key] ||= []).push(value);
      else if (headers[key] === undefined) headers[key] = value;
      else headers[key] += (key === "cookie" ? "; " : ", ") + value;
    }
    headers[sensitiveHeaders] = [];
    return headers;
  }
  function headerLimit(value) {
    if (value === undefined) return 65536;
    if (!Number.isSafeInteger(value) || value < 0)
      throw error("ERR_OUT_OF_RANGE","Invalid maxSendHeaderBlockLength",RangeError);
    return value;
  }
  // @ref LLP 0019.003#54-http2-server — apply the pre-compression
  // bound to each block, counting repeated names once per occurrence.
  function fitsBlock(pairs, limit, size = 17) {
    for (let i = 0; i < pairs.length; i += 2)
      size += 12 + pairs[i].length + pairs[i+1].length;
    return size <= limit;
  }
  function outgoingHeaders(headers, response) {
    if (!headers || typeof headers !== "object" || Array.isArray(headers))
      throw handle._ctx.argumentTypeError("headers","object",headers);
    const pairs = [], sent = Object.create(null);
    for (const raw of Object.keys(headers)) {
      if (response && raw === ":status") continue;
      const value = headers[raw];
      if (value === undefined) continue;
      const key = raw.toLowerCase();
      if (key.startsWith(":"))
        throw error("ERR_HTTP2_INVALID_PSEUDOHEADER","Invalid pseudoheader " + key,TypeError);
      http.validateHeaderName(key);
      if (["connection","upgrade","keep-alive","proxy-connection","transfer-encoding"].includes(key))
        throw error("ERR_HTTP2_INVALID_CONNECTION_HEADERS","Invalid HTTP/2 connection header " + key,TypeError);
      sent[key] = value;
      for (const item of Array.isArray(value) ? value : [value]) {
        const text = String(item);
        http.validateHeaderValue(key,text);
        pairs.push(key,text);
      }
    }
    const sensitive = headers[sensitiveHeaders];
    if (sensitive !== undefined) {
      if (!Array.isArray(sensitive)) throw error("ERR_INVALID_ARG_TYPE","Expected sensitive header names",TypeError);
      sent[sensitiveHeaders] = sensitive.map(String);
    }
    return {pairs,sent};
  }
  function requestHeaders(session, input) {
    const headers = Object.create(null);
    const pairs = [];
    for (const raw of Object.keys(input)) {
      const key = raw.toLowerCase();
      if (input[raw] === undefined) continue;
      if (key.startsWith(":")) {
        if (![":method",":scheme",":authority",":path"].includes(key))
          throw error("ERR_HTTP2_INVALID_PSEUDOHEADER", "Invalid pseudoheader " + key, TypeError);
        headers[key] = String(input[raw]);
        continue;
      }
      http.validateHeaderName(key);
      if (["connection","upgrade","keep-alive","proxy-connection","transfer-encoding"].includes(key) ||
          (key === "te" && input[raw] !== "trailers"))
        throw error("ERR_HTTP2_INVALID_CONNECTION_HEADERS", "Invalid HTTP/2 connection header " + key, TypeError);
      const list = Array.isArray(input[raw]) ? input[raw] : [input[raw]];
      for (const item of list) {
        const value = String(item);
        http.validateHeaderValue(key, value);
        pairs.push(key, value);
        if (headers[key] === undefined) headers[key] = input[raw];
      }
    }
    const method = headers[":method"] ??= "GET";
    const scheme = headers[":scheme"] ??= session._scheme;
    const authority = headers[":authority"] ??= headers.host || session._authority;
    const path = headers[":path"] ??= "/";
    if (method === "CONNECT") throw error("ERR_NOT_IMPLEMENTED", "HTTP/2 CONNECT tunnels are unavailable");
    if (scheme !== session._scheme || !authority || /[\s/?#]/.test(authority) || !path.startsWith("/") || /[\s#]/.test(path))
      throw error("ERR_HTTP2_INVALID_PSEUDOHEADER", "Invalid scheme, authority or path", TypeError);
    const sensitive = input[sensitiveHeaders];
    if (sensitive !== undefined && !Array.isArray(sensitive))
      throw error("ERR_INVALID_ARG_TYPE", "Expected an array of sensitive header names", TypeError);
    if (sensitive) headers[sensitiveHeaders] = sensitive.map(String);
    // Four pseudo-fields contribute their names and four field prefixes.
    const size = 17 + 4*12 + 29 + method.length + scheme.length + authority.length + path.length;
    const fits = fitsBlock(pairs,session._headerLimit,size);
    return {headers, pairs:[method, scheme + "://" + authority + path, ...pairs], fits};
  }
  function refresh(target) {
    if (target._timer) clearTimeout(target._timer);
    target._timer = target._timeout && !target.destroyed
      ? setTimeout(() => target.emit("timeout"), target._timeout).unref() : null;
  }
  function setTimeoutMs(ms, cb) {
    if (!Number.isFinite(ms) || ms < 0) throw error("ERR_OUT_OF_RANGE", "Invalid timeout", RangeError);
    if (cb) this.once("timeout", cb);
    this._timeout = ms;
    refresh(this);
    return this;
  }

  class Http2Stream extends Duplex {
    constructor(session) {
      super();
      Writable.call(this, {autoDestroy:false});
      this.session = session;
      this.pending = this.aborted = false;
      this.rstCode = 0;
      this.once("finish", () => this._close());
    }
    get writable() { return !this.destroyed && !this.writableEnded; }
    get bufferSize() { return this.writableLength; }
    _event(kind, value) {
      refresh(this);
      refresh(this.session);
      this.session.socket?._touch();
      if (kind === "ready") {
        this.pending = this._opening = false;
        this.id = value;
        this.emit("ready");
        this._pumpWrites();
      } else if (kind === "response" || kind === "responseEnd") {
        this.endAfterHeaders = kind === "responseEnd";
        this.emit("response", fields(value), this.endAfterHeaders ? 5 : 4, value);
      } else if (kind === "trailers") {
        this.emit("trailers", fields(value), 5, value);
      } else if (kind === "data") {
        this._frame = true;
        this.push(Buffer.from(value.buffer, value.byteOffset, value.byteLength));
      } else if (kind === "end") {
        this.push(null);
        if (!this.readableLength) this.read(0);
      } else if (kind === "written") {
        const cb = this._ack;
        this._ack = null;
        cb?.();
      } else if (kind === "reset") {
        this.rstCode = value;
        const err = value === 0 || value === 8 ? undefined :
          failure(["ERR_HTTP2_STREAM_ERROR","Stream closed with error code " + value,value]);
        this._peerReset(err);
      } else if (kind === "error") {
        this.rstCode = Number(value[2]);
        this.destroy(failure(value));
      }
    }
    _peerReset(err) { this.destroy(err); }
    _pullBody() {
      if (this._frame) { this._frame = false; host.h2Read(this._id); }
    }
    _write(chunk, enc, done) {
      let offset = 0;
      const send = err => {
        if (err || offset >= chunk.length) return done(err);
        const piece = chunk.subarray(offset, offset + 65536);
        offset += piece.length;
        this._ack = send;
        if (!host.h2Write(this._id, piece)) {
          this._ack = null;
          done(error("ERR_HTTP2_INVALID_STREAM", "Cannot write to a closed stream"));
        }
      };
      send();
    }
    _final(done) {
      if (this._endStream) return done();
      if (this._waitForTrailers) {
        // The last DATA write has been acknowledged. A listener may
        // provide the trailers on a later turn, even after finish.
        done();
        proc.nextTick(() => {
          if (this.destroyed || !this._waitForTrailers) return;
          this._trailersReady = true;
          if (!this.emit("wantTrailers")) this.sendTrailers({});
        });
        return;
      }
      this._ack = done;
      if (!host.h2Write(this._id, null)) {
        this._ack = null;
        done(error("ERR_HTTP2_INVALID_STREAM", "Cannot end a closed stream"));
      }
    }
    _frameError(code = 6) {
      proc.nextTick(() => {
        if (this.destroyed) return;
        this.emit("frameError",1,6,this.id);
        this._event("reset",code);
        this.session.close();
      });
    }
    sendTrailers(headers) {
      if (this.destroyed || this.closed) throw error("ERR_HTTP2_INVALID_STREAM","Stream closed");
      if (this.sentTrailers) throw error("ERR_HTTP2_TRAILERS_ALREADY_SENT","Trailers have already been sent");
      if (!this._trailersReady) throw error("ERR_HTTP2_TRAILERS_NOT_READY","Trailers are not ready");
      const {pairs,sent} = outgoingHeaders(headers,false);
      this.sentTrailers = sent;
      if (pairs.length && !fitsBlock(pairs,this.session._headerLimit)) return this._frameError();
      this._ack = err => {
        this._waitForTrailers = false;
        if (!err) this._close();
      };
      if (!host.h2Write(this._id,null,pairs.length ? pairs : undefined,sent[sensitiveHeaders])) {
        this._ack = null;
        this.destroy(error("ERR_HTTP2_INVALID_STREAM","Cannot send trailers on a closed stream"));
      }
    }
    _close() {
      if (this.readableEnded && this.writableFinished && !this._waitForTrailers) this.destroy();
    }
    close(code = 0, cb) {
      if (cb) this.once("close", cb);
      if (this.destroyed) return;
      this.rstCode = code;
      this.destroy();
    }
    destroy(err) {
      if (this.destroyed) return this;
      const session = this.session;
      if (this._signal) this._signal.removeEventListener("abort", this._abort);
      if (err && !this.rstCode) this.rstCode = err.code === "ABORT_ERR" ? 8 : 2;
      active.delete(this._id);
      if (this._id !== undefined) host.h2Close(this._id, this.rstCode);
      if (!this.writableEnded && !this.aborted) { this.aborted = true; this.emit("aborted"); }
      this.readable = false;
      this.readableBuffer.length = this.readableLength = 0;
      session._streams.delete(this);
      const ack = this._ack;
      this._ack = null;
      Writable.prototype.destroy.call(this, err);
      refresh(this);
      if (ack) ack(err || error("ERR_HTTP2_STREAM_CANCEL", "Stream closed"));
      session._maybeClose?.();
      return this;
    }
  }
  // Reuse the writable queue, including write callbacks, corking and drain.
  Http2Stream.prototype.setTimeout = setTimeoutMs;

  class ClientHttp2Stream extends Http2Stream {
    constructor(session, fields, opts) {
      super(session);
      this.sentHeaders = fields.headers;
      this.pending = true;
      const method = this.sentHeaders[":method"];
      this._endStream = opts.endStream ?? ["GET","HEAD","DELETE"].includes(method);
      this._waitForTrailers = !this._endStream && !!opts.waitForTrailers;
      // A request body can queue its first chunk before the round trip
      // through ready. Rust posts ready before acknowledging that write.
      // A bodyless request finishes locally, so keep it gated on ready.
      this._opening = this._endStream || !fields.fits;
      if (fields.fits) {
        register(this, host.h2Request(session._id, fields.pairs, this._endStream, this.sentHeaders[sensitiveHeaders]));
      } else {
        // The request was refused before it had a wire stream.
        session._streams.add(this);
        this._frameError(7);
      }
      if (this._endStream) this.end();
      if (opts.signal) {
        this._signal = opts.signal;
        this._abort = () => {
          const err = error("ABORT_ERR", "The operation was aborted");
          err.name = "AbortError";
          err.cause = opts.signal.reason;
          this.destroy(err);
        };
        if (opts.signal.aborted) proc.nextTick(this._abort);
        else opts.signal.addEventListener("abort", this._abort, {once:true});
      }
    }
    _peerReset(err) {
      // @ref LLP 0019.003#53-http2-client — a peer can stop an open
      // upload. Finish the writer locally and drain any received data.
      this._endStream = true;
      this._waitForTrailers = false;
      if (!this.writableEnded) {
        this.aborted = true;
        this.emit("aborted");
        if (this.destroyed) return;
        this.end();
      }
      if (this._writingItem) {
        // A blocked write still owns its callback. Fail it on close,
        // after delivering any response, without claiming it was sent.
        if (!err && !this.readableEnded) this.once("end", () => this.destroy());
        else return this.destroy(err);
      } else if (this._ack) {
        // A pending _final no longer has a transport to acknowledge it.
        const done = this._ack;
        this._ack = null;
        done();
      }
      if (err) this.destroy(err);
      else if (!this._eof) this._event("end");
      else this._close();
    }
  }
  class ClientHttp2Session extends EventEmitter {
    constructor(url, options) {
      super();
      const secure = url.protocol === "https:";
      if (!secure && url.protocol !== "http:")
        throw error("ERR_HTTP2_UNSUPPORTED_PROTOCOL", "Unsupported protocol " + url.protocol, TypeError);
      if (options.createConnection !== undefined && typeof options.createConnection !== "function")
        throw handle._ctx.argumentTypeError("options.createConnection","function",options.createConnection);
      if (!options.createConnection && (options.lookup || options.socketPath || options.localAddress))
        throw error("ERR_NOT_IMPLEMENTED", "Custom HTTP/2 connection options are unavailable");
      const config = secure && !options.createConnection ? tlsForSession(options) : undefined;
      if (options.settings?.enablePush || options.settings?.enableConnectProtocol || options.settings?.customSettings)
        throw error("ERR_NOT_IMPLEMENTED", "Server push, extended CONNECT and custom wire settings are unavailable");
      this._authority = url.host;
      this._headerLimit = headerLimit(options.maxSendHeaderBlockLength);
      this._scheme = secure ? "https" : "http";
      this._streams = new Set();
      this.connecting = true;
      this.closed = this.destroyed = false;
      this.type = 1;
      const hostname = url.hostname.replace(/^\[|\]$/g, "");
      const servername = secure ? String(options.servername || hostname) : undefined;
      const settings = getPackedSettings(options.settings);
      this.localSettings = {...getDefaultSettings(),enablePush:false,maxHeaderListSize:65535,maxHeaderSize:65535,
        ...getUnpackedSettings(settings)};
      this.remoteSettings = getDefaultSettings();
      this.pendingSettingsAck = true;
      const port = Number(url.port || (secure ? 443 : 80));
      if (!options.createConnection) {
        register(this, host.h2Connect(hostname,port,servername,config,settings));
        return;
      }
      const socket = options.createConnection(url,options);
      if (!socket || ["on","once","off","pipe","write","end","destroy"].some(k=>typeof socket[k] !== "function"))
        throw handle._ctx.argumentTypeError("socket","Duplex",socket);
      const [id, wire] = host.h2Connect(hostname,port,servername,config,settings,true);
      register(this,id);
      this._attach(socket,handle._ctx.childPipe(wire).unref(),secure);
    }
    // @ref LLP 0019.003#53-http2-client — the returned Duplex is the
    // only transport. Preserve buffered input, backpressure and ownership.
    _attach(socket,wire,secure) {
      this.socket = socket;
      const event = secure ? "secureConnect" : "connect";
      const fail = err => this.destroy(err);
      const eof = () => {
        if (!this._attached) fail(error("ERR_HTTP2_SOCKET_UNBOUND","Socket closed before connect"));
        else if (!wire.writableEnded && !wire.destroyed) wire.end();
      };
      const start = () => {
        if (this.destroyed) return;
        if (secure && (!socket.encrypted || !socket.authorized || socket.alpnProtocol !== "h2"))
          return fail(error("ERR_TLS_HANDSHAKE_FAILED","Expected a verified TLS socket with h2"));
        this._attached = true;
        try { socket.pipe(wire).pipe(socket); }
        catch (err) { return fail(err); }
        // Grant the session its first read only after the pipe is live.
        host.h2Read(this._id);
      };
      socket.on("error",fail).once("close",eof);
      wire.on("error",fail);
      this._release = () => {
        socket.off(event,start).off("close",eof).off("error",fail);
        socket.unpipe?.(wire);
        wire.unpipe(socket);
        wire.destroy();
        socket.destroy();
      };
      if (socket.destroyed) proc.nextTick(eof);
      else if (socket.connecting || socket.secureConnecting) socket.once(event,start);
      else proc.nextTick(start);
    }
    _event(kind, value) {
      refresh(this);
      if (kind === "connect") {
        this.connecting = false;
        this.encrypted = this._scheme === "https";
        this.alpnProtocol = this.encrypted ? "h2" : "h2c";
        this.emit("connect", this, this.socket);
      } else if (kind === "remoteSettings") {
        this.remoteSettings = {...this.remoteSettings,...getUnpackedSettings(value)};
        this.emit("remoteSettings",{...this.remoteSettings});
      } else if (kind === "localSettings") {
        this.pendingSettingsAck = false;
        this.emit("localSettings",{...this.localSettings});
      } else if (kind === "error") this.destroy(failure(value));
      else if (kind === "close") {
        // The transport drained its response tasks. A paused reader may
        // still hold the final bytes in JS. Let it consume them and emit
        // end before closing the session. Unassigned requests cannot run.
        for (const stream of this._streams) {
          if (stream.pending) stream.destroy(error("ERR_HTTP2_STREAM_CANCEL","Session closed"));
        }
        this.close();
      }
    }
    request(headers = {}, options = {}) {
      if (this.closed || this.destroyed) throw error("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
      return new ClientHttp2Stream(this, requestHeaders(this, headers), options);
    }
    ref() { host.h2Ref(this._id, true); this.socket?.ref?.(); return this; }
    unref() { host.h2Ref(this._id, false); this.socket?.unref?.(); return this; }
    close(cb) {
      if (cb) this.once("close", cb);
      this.closed = true;
      this._maybeClose();
    }
    _maybeClose() {
      if (this.closed && !this._streams.size) this.destroy();
    }
    destroy(err) {
      if (this.destroyed) return;
      this.destroyed = this.closed = true;
      this.connecting = false;
      refresh(this);
      active.delete(this._id);
      for (const stream of this._streams) stream.destroy(err);
      host.h2Close(this._id);
      this._release?.();
      proc.nextTick(() => {
        if (err) this.emit("error", err);
        this.emit("close");
      });
    }
  }
  ClientHttp2Session.prototype.setTimeout = setTimeoutMs;
  function connect(authority, options, listener) {
    if (typeof options === "function") { listener = options; options = undefined; }
    const session = new ClientHttp2Session(new URL(String(authority)), options || {});
    if (listener) session.once("connect", listener);
    return session;
  }
  // @ref LLP 0019.003#47-node-and-web-streams — HTTP adapters choose
  // the authority and body reader by testing the incoming request type.
  class Http2ServerRequest extends modules["node:stream"].Readable {
    constructor(stream, headers, options, rawHeaders) {
      super({highWaterMark:stream.readableHighWaterMark, autoDestroy:false});
      this.stream = stream;
      this.headers = headers;
      this.rawHeaders = rawHeaders;
      this.trailers = Object.create(null);
      this.rawTrailers = [];
      this.aborted = this.complete = false;
      stream.pause();
      stream.on("data",chunk => { if (!this.push(chunk)) stream.pause(); });
      stream.on("trailers",(values,flags,raw) => {
        Object.assign(this.trailers,values);
        if (raw) this.rawTrailers.push(...raw);
      });
      stream.on("timeout",() => this.emit("timeout"));
      stream.once("aborted",() => { this.aborted = this.complete = true; this.emit("aborted"); });
      stream.once("end",() => { this.complete = true; this.push(null); });
      // A native stream reports its error to the session. The compatibility
      // wrappers see aborted/close without receiving a second error.
      if (!(stream instanceof ServerHttp2Stream)) stream.once("error",err => this.destroy(err));
      stream.once("close",() => {
        if (this.readableEnded || !this.complete || this.aborted) this._close();
        else this.once("end",() => this._close());
      });
    }
    _read() { this.stream.resume(); }
    _destroy(err,done) { this.stream.destroy(err); done(err); }
    get method() { return this.headers[":method"]; }
    set method(value) {
      if (typeof value !== "string") throw handle._ctx.argumentTypeError("method","string",value);
      if (!value.trim()) throw error("ERR_INVALID_ARG_VALUE","The argument 'method' is invalid. Received '" + value + "'",TypeError);
      this.headers[":method"] = value.trim().toUpperCase();
    }
    get authority() { return this.headers[":authority"] || this.headers.host; }
    get scheme() { return this.headers[":scheme"]; }
    get url() { return this.headers[":path"]; }
    set url(value) { this.headers[":path"] = value; }
    get socket() { return this.stream.session?.socket; }
    get connection() { return this.socket; }
    get httpVersion() { return "2.0"; }
    get httpVersionMajor() { return 2; }
    get httpVersionMinor() { return 0; }
    setTimeout(ms,callback) {
      if (callback) this.once("timeout",callback);
      this.stream.setTimeout(ms);
      return this;
    }
  }
  // @ref LLP 0019.003#54-http2-server — a request event and a stream
  // event address the same duplex, with one response head per stream.
  class ServerHttp2Stream extends Http2Stream {
    constructor(session, handleId, streamId, method, end) {
      super(session);
      register(this,handleId);
      this.id = streamId;
      this.endAfterHeaders = end;
      this.headRequest = method === "HEAD";
      this.headersSent = false;
    }
    respond(headers = {}, options = {}) {
      if (this.destroyed) throw error("ERR_HTTP2_INVALID_STREAM","Stream closed");
      if (this.headersSent) throw error("ERR_HTTP2_HEADERS_SENT","Response has already been initiated.");
      const status = Number(headers[":status"] ?? 200);
      if (!Number.isInteger(status) || status < 200 || status > 599)
        throw error("ERR_HTTP2_STATUS_INVALID","Invalid status code: " + status, RangeError);
      const {pairs,sent} = outgoingHeaders(headers,true);
      sent[":status"] = status;
      if (options.sendDate !== false && sent.date === undefined) {
        sent.date = utcString.call(new Date());
        pairs.push("date",sent.date);
      }
      const end = !!options.endStream || this.headRequest || status === 204 || status === 205 || status === 304;
      // The :status field contributes 12 + 7 + 3 bytes to the bound.
      if (!fitsBlock(pairs,this.session._headerLimit,17+22)) this._frameError();
      else if (!host.h2Respond(this._id,status,pairs,end,sent[sensitiveHeaders]))
        throw error("ERR_HTTP2_INVALID_STREAM","Stream closed");
      this.sentHeaders = sent;
      this.headersSent = true;
      this._endStream = end;
      this._waitForTrailers = !end && !!options.waitForTrailers;
      if (end && !this.writableEnded) this.end();
    }
    _write(chunk,encoding,done) {
      if (!this.headersSent) this.respond();
      if (this._endStream) return done();
      super._write(chunk,encoding,done);
    }
    _final(done) {
      if (!this.headersSent) this.respond();
      if (this._endStream) {
        this._ack = done;
        return;
      }
      super._final(done);
    }
  }
  let warnedStatus = false;
  function warnStatus() {
    if (warnedStatus) return;
    warnedStatus = true;
    proc.emitWarning("Status message is not supported by HTTP/2 (RFC7540 8.1.2.4)","UnsupportedWarning");
  }
  function headerKey(name) {
    if (typeof name !== "string") throw handle._ctx.argumentTypeError("name","string",name);
    return name.trim().toLowerCase();
  }
  class Http2ServerResponse extends modules["node:stream"].Stream {
    constructor(stream) {
      super();
      this.stream = stream;
      this.statusCode = 200;
      this.sendDate = true;
      this._headers = Object.create(null);
      this._trailers = Object.create(null);
      stream.on("wantTrailers",()=>stream.sendTrailers(this._trailers));
      this._ended = false;
      for (const name of ["drain","timeout"]) stream.on(name,()=>this.emit(name));
      stream.once("finish",()=>{ if (this._ended) this._finish(); });
      stream.once("close",()=>{
        this._finish();
        this.emit("close");
      });
    }
    _finish() {
      if (this._finishEmitted) return;
      this._finishEmitted = true;
      this.emit("finish");
    }
    get socket() { return this.writableFinished ? undefined : this.stream.session.socket; }
    get connection() { return this.socket; }
    get headersSent() { return this.stream.headersSent; }
    get _header() { return this.headersSent; }
    get statusCode() { return this._status; }
    set statusCode(value) {
      const code = Number(value);
      if (code >= 100 && code < 200)
        throw error("ERR_HTTP2_INFO_STATUS_NOT_ALLOWED","Informational status codes cannot be used",RangeError);
      if (!Number.isInteger(code) || code < 200 || code > 599)
        throw error("ERR_HTTP2_STATUS_INVALID","Invalid status code: " + value,RangeError);
      this._status = code;
    }
    get statusMessage() { warnStatus(); return ""; }
    set statusMessage(value) { warnStatus(); }
    get finished() { return this.writableEnded; }
    get writable() { return !this.destroyed && !this._ended; }
    get writableEnded() { return this._ended; }
    get writableFinished() { return this._ended && this.stream.writableFinished; }
    get writableLength() { return this.stream.writableLength; }
    get writableHighWaterMark() { return this.stream.writableHighWaterMark; }
    get writableNeedDrain() { return this.stream.writableNeedDrain; }
    get destroyed() { return this.stream.destroyed; }
    get closed() { return this.stream.closed; }
    cork() { this.stream.cork(); }
    uncork() { this.stream.uncork(); }
    destroy(err) { this.stream.destroy(err); return this; }
    setTimeout(ms,cb) {
      if (cb) this.once("timeout",cb);
      this.stream.setTimeout(ms);
      return this;
    }
    _checkHeaders() {
      if (this.headersSent) throw error("ERR_HTTP2_HEADERS_SENT","Response has already been initiated.");
    }
    _setField(fields,name,value) {
      const key = headerKey(name);
      if (key.startsWith(":")) throw error("ERR_HTTP2_PSEUDOHEADER_NOT_ALLOWED","Cannot set HTTP/2 pseudo-headers",TypeError);
      http.validateHeaderName(key);
      if (value == null)
        throw error("ERR_HTTP2_INVALID_HEADER_VALUE",'Invalid value "' + value + '" for header "' + key + '"',TypeError);
      fields[key] = value;
    }
    setTrailer(name,value) { this._setField(this._trailers,name,value); }
    addTrailers(headers) {
      for (const name of Object.keys(headers)) this.setTrailer(name,headers[name]);
    }
    setHeader(name,value) {
      this._checkHeaders();
      this._setField(this._headers,name,value);
      return this;
    }
    appendHeader(name,value) {
      const current = this.getHeader(name);
      return this.setHeader(name,current === undefined ? value : [].concat(current,value));
    }
    getHeader(name) { return this._headers[headerKey(name)]; }
    hasHeader(name) { return Object.hasOwn(this._headers,headerKey(name)); }
    removeHeader(name) {
      this._checkHeaders();
      const key = headerKey(name);
      if (key === "date") this.sendDate = false;
      delete this._headers[key];
    }
    writeHead(status,reason,headers) {
      if (this.destroyed || this.writableFinished) return this;
      this._checkHeaders();
      if (typeof reason === "object") headers = reason;
      else if (typeof reason === "string") warnStatus();
      if (Array.isArray(headers)) {
        if (Array.isArray(headers[0])) {
          for (const [name,value] of headers) this.appendHeader(name,value);
        } else {
          if (headers.length % 2) throw error("ERR_INVALID_ARG_VALUE","Expected header pairs",TypeError);
          for (let i=0; i<headers.length; i+=2) this.appendHeader(headers[i],headers[i+1]);
        }
      } else if (headers) {
        for (const key of Object.keys(headers)) this.setHeader(key,headers[key]);
      }
      this.statusCode = Number(status);
      this.stream.respond({...this._headers,":status":this.statusCode},{sendDate:this.sendDate,waitForTrailers:true});
      return this;
    }
    flushHeaders() { if (!this.headersSent) this.writeHead(this.statusCode); }
    write(chunk,encoding,cb) {
      if (this.destroyed || this._ended) {
        if (typeof encoding === "function") cb = encoding;
        const err = this.destroyed ? error("ERR_HTTP2_INVALID_STREAM","Stream closed")
          : error("ERR_STREAM_WRITE_AFTER_END","write after end");
        if (cb && (!this.destroyed || this.closed)) proc.nextTick(cb,err);
        return false;
      }
      this.flushHeaders();
      if (!this.stream._endStream) return this.stream.write(chunk,encoding,cb);
      if (typeof encoding === "function") cb = encoding;
      if (cb) proc.nextTick(cb);
      return true;
    }
    end(chunk,encoding,cb) {
      if (typeof chunk === "function") {cb = chunk; chunk = undefined;}
      if (typeof encoding === "function") {cb = encoding; encoding = undefined;}
      if (cb) {
        if (this._finishEmitted) proc.nextTick(cb);
        else this.once("finish",cb);
      }
      if (this._ended || this.destroyed) return this;
      this.flushHeaders();
      this._ended = true;
      if (this.stream.writableFinished) proc.nextTick(()=>this._finish());
      else if (!this.stream._endStream) this.stream.end(chunk,encoding);
      if (this.req?.readableFlowing === null && !this.req.listenerCount("readable")) this.req.resume();
      return this;
    }
  }
  for (const name of ["setHeaders","getHeaders","getHeaderNames"]) {
    Object.defineProperty(Http2ServerResponse.prototype,name,
      Object.getOwnPropertyDescriptor(http.OutgoingMessage.prototype,name));
  }

  const serverSessions = new Map();
  class ServerHttp2Session extends EventEmitter {
    constructor(socket) {
      super();
      this.socket = socket;
      this.server = socket.server;
      this._headerLimit = handle._ctx.h2Servers.get(this.server).headerLimit;
      this.type = 0;
      this.encrypted = !!socket.encrypted;
      this.alpnProtocol = this.encrypted ? "h2" : "h2c";
      this.connecting = this.closed = this.destroyed = false;
      this._streams = new Set();
      const id = socket._connectionId;
      this._dispatch = bindContext((streamId,values)=>dispatch(this,streamId,values));
      serverSessions.set(id,this);
      socket.once("close",()=>{
        serverSessions.delete(id);
        this.closed = this.destroyed = true;
        refresh(this);
        for (const stream of this._streams) stream.destroy();
        this.emit("close");
      });
    }
    ref() { this.socket.ref(); return this; }
    unref() { this.socket.unref(); return this; }
    close(cb) {
      if (cb) this.once("close",cb);
      if (!this.closed) {
        this.closed = true;
        this.socket.end();
      }
    }
    destroy(err) {
      if (this.destroyed) return;
      this.closed = this.destroyed = true;
      this.socket.destroy();
      if (err) this.emit("error",err);
    }
  }
  ServerHttp2Session.prototype.setTimeout = setTimeoutMs;
  handle._ctx.h2Session = socket => {
    const session = new ServerHttp2Session(socket);
    socket.server.emit("session",session);
  };
  function incoming(id, values) {
    const session = serverSessions.get(Number(values[0]));
    if (!session || session.destroyed) return host.h2Close(id,8);
    session._dispatch(id,values);
  }
  function dispatch(session,id,values) {
    const server = session.server;
    session.socket._touch();
    refresh(session);
    const pairs = values.slice(3), headers = fields(pairs), flags = Number(values[2]);
    const stream = new ServerHttp2Stream(session,id,Number(values[1]),headers[":method"],!!(flags&1));
    stream.on("error",err=>session.emit("streamError",err,stream));
    const handledSession = session.emit("stream",stream,headers,flags,pairs);
    const handled = server.emit("stream",stream,headers,flags,pairs);
    if (server.listenerCount("request")) {
      const req = new Http2ServerRequest(stream,headers,{},pairs);
      const res = new Http2ServerResponse(stream);
      res.req = req;
      server.emit("request",req,res);
    } else if (!handled && !handledSession) stream.close(7);
  }

  function h2Server(secure,options,listener) {
    if (typeof options === "function") { listener = options; options = {}; }
    const {allowHTTP1 = false,settings = {},maxSessionMemory = 10,maxSendHeaderBlockLength,...rest} = options || {};
    if (!Number.isFinite(maxSessionMemory) || maxSessionMemory < 1)
      throw error("ERR_OUT_OF_RANGE","Invalid maxSessionMemory",RangeError);
    if (settings.enableConnectProtocol || settings.customSettings)
      throw error("ERR_NOT_IMPLEMENTED","Custom settings and extended CONNECT are unavailable");
    const mod = secure ? modules["node:https"] : http;
    const server = mod.createServer(rest,listener);
    handle._ctx.h2Servers.set(server,{allowHTTP1:!!allowHTTP1,settings:getPackedSettings(settings),
      maxSessionMemory,headerLimit:headerLimit(maxSendHeaderBlockLength)});
    return server;
  }
  function createServer(options,listener) { return h2Server(false,options,listener); }
  function createSecureServer(options,listener) { return h2Server(true,options,listener); }
  const http2 = modules["node:http2"] = {
    Http2ServerRequest, Http2ServerResponse, createServer, createSecureServer,
    connect, sensitiveHeaders, getDefaultSettings, getPackedSettings, getUnpackedSettings,
    get constants() {
      const value = makeConstants();
      Object.defineProperty(http2, "constants", {value, writable:true, configurable:true, enumerable:true});
      return value;
    },
  };
}
