// @ref LLP 0019.003#53-http2-client — one JS duplex per independent protocol stream.
export function init(host, handle) {
  const {modules, proc, EventEmitter, Buffer, Writable, bindContext, validateTls, caBundle} = handle._ctx;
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
    const codes = ("NO_ERROR PROTOCOL_ERROR INTERNAL_ERROR FLOW_CONTROL_ERROR SETTINGS_TIMEOUT STREAM_CLOSED FRAME_SIZE_ERROR " +
      "REFUSED_STREAM CANCEL COMPRESSION_ERROR CONNECT_ERROR ENHANCE_YOUR_CALM INADEQUATE_SECURITY HTTP_1_1_REQUIRED").split(" ");
    codes.forEach((key, i) => { c["NGHTTP2_" + key] = i; });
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
    active.set(id, bindContext((kind, value) => target._event(kind, value)));
  }
  handle.onHttp2 = (id, kind, value) => active.get(id)?.(kind, value);
  function failure(info) {
    return Object.assign(error(info[0], info[1]), {errno:Number(info[2])});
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
    return {headers, pairs:[method, scheme + "://" + authority + path, ...pairs]};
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

  class ClientHttp2Stream extends Duplex {
    constructor(session, fields, opts) {
      super();
      Writable.call(this, {autoDestroy:false});
      this.session = session;
      this.sentHeaders = fields.headers;
      this.pending = true;
      this.rstCode = 0;
      this.aborted = false;
      this._opening = true;
      const method = this.sentHeaders[":method"];
      this._endStream = opts.endStream ?? ["GET","HEAD","DELETE"].includes(method);
      register(this, host.h2Request(session._id, fields.pairs, this._endStream, this.sentHeaders[sensitiveHeaders]));
      session._streams.add(this);
      this.once("finish", () => this._close());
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
    get writable() { return !this.destroyed && !this.writableEnded; }
    get bufferSize() { return this.writableLength; }
    _event(kind, value) {
      refresh(this);
      refresh(this.session);
      if (kind === "ready") {
        this.pending = this._opening = false;
        this.id = value;
        this.emit("ready");
        this._pumpWrites();
      } else if (kind === "response" || kind === "trailers") {
        this.emit(kind, fields(value), kind === "trailers" ? 5 : 4, value);
      } else if (kind === "data") {
        this._frame = true;
        this.push(Buffer.from(value.buffer, value.byteOffset, value.byteLength));
      } else if (kind === "end") this.push(null);
      else if (kind === "written") {
        const cb = this._ack;
        this._ack = null;
        cb?.();
      } else if (kind === "error") {
        this.rstCode = Number(value[2]);
        this.destroy(failure(value));
      }
    }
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
      this._ack = done;
      if (!host.h2Write(this._id, null)) {
        this._ack = null;
        done(error("ERR_HTTP2_INVALID_STREAM", "Cannot end a closed stream"));
      }
    }
    _close() {
      if (this.readableEnded && this.writableFinished) this.destroy();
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
      host.h2Close(this._id, this.rstCode);
      if (!this.writableEnded) { this.aborted = true; this.emit("aborted"); }
      this.readable = false;
      this.readableBuffer.length = this.readableLength = 0;
      session._streams.delete(this);
      const ack = this._ack;
      this._ack = null;
      Writable.prototype.destroy.call(this, err);
      refresh(this);
      if (ack) ack(err || error("ERR_HTTP2_STREAM_CANCEL", "Stream closed"));
      session._maybeClose();
      return this;
    }
  }
  // Reuse the writable queue, including write callbacks, corking and drain.
  ClientHttp2Stream.prototype.setTimeout = setTimeoutMs;

  class ClientHttp2Session extends EventEmitter {
    constructor(url, options) {
      super();
      const secure = url.protocol === "https:";
      if (!secure && url.protocol !== "http:")
        throw error("ERR_HTTP2_UNSUPPORTED_PROTOCOL", "Unsupported protocol " + url.protocol, TypeError);
      if (options.createConnection || options.lookup || options.socketPath || options.localAddress)
        throw error("ERR_NOT_IMPLEMENTED", "Custom HTTP/2 connection options are unavailable");
      if (secure) validateTls(options);
      if (options.settings?.enablePush || options.settings?.enableConnectProtocol || options.settings?.customSettings)
        throw error("ERR_NOT_IMPLEMENTED", "Server push, extended CONNECT and custom wire settings are unavailable");
      this._authority = url.host;
      this._scheme = secure ? "https" : "http";
      this._streams = new Set();
      this.connecting = true;
      this.closed = this.destroyed = false;
      this.type = 1;
      const hostname = url.hostname.replace(/^\[|\]$/g, "");
      const servername = secure ? String(options.servername || hostname) : undefined;
      const settings = getPackedSettings(options.settings);
      register(this, host.h2Connect(hostname, Number(url.port || (secure ? 443 : 80)), servername, caBundle(options.ca), settings));
    }
    _event(kind, value) {
      refresh(this);
      if (kind === "connect") {
        this.connecting = false;
        this.encrypted = this._scheme === "https";
        this.alpnProtocol = this.encrypted ? "h2" : "h2c";
        this.emit("connect", this);
      } else if (kind === "error") this.destroy(failure(value));
      else if (kind === "close") this.destroy();
    }
    request(headers = {}, options = {}) {
      if (this.closed || this.destroyed) throw error("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
      if (options.waitForTrailers) throw error("ERR_NOT_IMPLEMENTED", "Request trailers are unavailable");
      return new ClientHttp2Stream(this, requestHeaders(this, headers), options);
    }
    ref() { host.h2Ref(this._id, true); return this; }
    unref() { host.h2Ref(this._id, false); return this; }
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
      for (const stream of this._streams) stream.destroy(err || error("ERR_HTTP2_STREAM_CANCEL", "Session closed"));
      host.h2Close(this._id);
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
      stream.once("aborted",() => { this.aborted = true; this.emit("aborted"); });
      stream.once("end",() => { this.complete = true; this.push(null); });
      stream.once("error",err => this.destroy(err));
      stream.once("close",() => {
        if (this.readableEnded || !this.complete) this._close();
        else this.once("end",() => this._close());
      });
    }
    _read() { this.stream.resume(); }
    _destroy(err,done) { this.stream.destroy(err); done(err); }
    get method() { return this.headers[":method"]; }
    set method(value) { this.headers[":method"] = String(value).trim().toUpperCase(); }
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
  const http2 = modules["node:http2"] = {
    Http2ServerRequest,
    connect, sensitiveHeaders, getDefaultSettings, getPackedSettings, getUnpackedSettings,
    get constants() {
      const value = makeConstants();
      Object.defineProperty(http2, "constants", {value, writable:true, configurable:true, enumerable:true});
      return value;
    },
  };
}
