// @ref LLP 0019.003#5-http-server — shared by the HTTP/1 client and server.
// Only the standalone network profile installs the HTTP message constructors.
export function init(host, handle) {
  // Keep automatic HTTP dates independent of application clock hooks.
  const utcString = globalThis.Date.prototype.toUTCString;
  const ctx = handle._ctx;
  const {Date} = globalThis;
  const now = Date.now;
  let dateSecond, dateHeader;
  function httpDate() {
    const ms = now();
    const second = Math.floor(ms / 1000);
    if (second !== dateSecond) {
      dateHeader = utcString.call(new Date(ms));
      dateSecond = second;
    }
    return dateHeader;
  }
  const {EventEmitter, Readable, Writable, Buffer, modules, proc} = ctx;
  const finished = modules["node:diagnostics_channel"].channel("http.server.response.finish");
  const error = (code, message, Type = Error) => Object.assign(new Type(message), {code});

  // Node v26.7.0 spellings. Routers use these to enumerate routes and
  // supply a response body when no handler accepted the request.
  // The callback parser reports numeric indices. Only http.METHODS is sorted.
  const methods = [
    "DELETE", "GET", "HEAD", "POST", "PUT", "CONNECT", "OPTIONS", "TRACE", "COPY",
    "LOCK", "MKCOL", "MOVE", "PROPFIND", "PROPPATCH", "SEARCH", "UNLOCK", "BIND",
    "REBIND", "UNBIND", "ACL", "REPORT", "MKACTIVITY", "CHECKOUT", "MERGE", "M-SEARCH",
    "NOTIFY", "SUBSCRIBE", "UNSUBSCRIBE", "PATCH", "PURGE", "MKCALENDAR", "LINK",
    "UNLINK", "SOURCE", "QUERY",
  ];
  const METHODS = methods.slice().sort();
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

  const token = value => /^[!#$%&'*+.^_`|~0-9a-z-]+$/i.test(value);
  const invalid = (value, relaxed) => relaxed ? /[\0\r\n\u0100-\uffff]/.test(value) :
    /[^\t\x20-\x7e\x80-\xff]/.test(value);
  function validateHeaderName(name, label = "Header name") {
    if (typeof name !== "string" || !token(name)) {
      const e = new TypeError(label + ' must be a valid HTTP token ["' + name + '"]');
      e.code = "ERR_INVALID_HTTP_TOKEN";
      throw e;
    }
  }
  function validateHeaderValue(name, value, field = "header") {
    if (value === undefined) {
      const e = new TypeError('Invalid value "undefined" for header "' + name + '"');
      e.code = "ERR_HTTP_INVALID_HEADER_VALUE";
      throw e;
    }
    if (invalid(String(value))) {
      const e = new TypeError('Invalid character in ' + field + ' content ["' + name + '"]');
      e.code = "ERR_INVALID_CHAR";
      throw e;
    }
  }

  // @ref LLP 0019.003#52-http-client — one public message type for both halves of HTTP.
  const singleHeaders = new Set(["age", "authorization", "content-length", "content-type",
    "etag", "expires", "from", "host", "if-modified-since", "if-unmodified-since",
    "last-modified", "location", "max-forwards", "proxy-authorization", "referer",
    "retry-after", "server", "user-agent"]);

  class IncomingImpl extends Readable {
    constructor(socket) {
      super();
      initIncoming.call(this,socket);
    }
    get connection() { return this.socket; }
    set connection(socket) { this.socket = socket; }
    get readableEncoding() { return this._encoding; }
    read(size) {
      // Prefetch fills the queue without taking ownership from a later
      // consumer. An application read, including read(0), does take it.
      // @ref LLP 0019.003#5-http-server — resume and readable both poll
      // after EOF. Keep the calls observable, but schedule end only once.
      // A listener can unshift bytes between polls and restore normal reads.
      if (this._dumped && this._eof && !this.readableLength && (size === undefined || size === 0)) {
        if (size === undefined) this._emittedReadable = false;
        if (!this._endScheduled && !this.readableEnded) this._scheduleEnd();
        return null;
      }
      if (!this._readingMore && !this._dumped) this._consuming = true;
      return super.read(size);
    }
    get signal() {
      if (!this._ac) {
        this._ac = new AbortController();
        if (this.aborted || this._optimizedEmpty) this._ac.abort();
      }
      return this._ac.signal;
    }
    // @ref LLP 0019.003#5-http-server — an untouched request still
    // needs to reach EOF. A reader that stopped mid-body owns its demand.
    _dump() {
      if (this.destroyed || this._dumped || this._consuming || this._resumeScheduled) return;
      this._dumped = true;
      this.removeAllListeners("data");
      this.resume();
    }
    _addHeaderLines(lines, trailers = false, count = 0) {
      const headers = trailers ? this.trailers : this.headers;
      const distinct = trailers ? this.trailersDistinct : this.headersDistinct;
      const raw = trailers ? this.rawTrailers : this.rawHeaders;
      for (let i = 0; i < lines.length; i += 2) {
        const name = lines[i], value = lines[i+1], key = name.toLowerCase();
        raw.push(name, value);
        if (count > 0 && i >= 2 * count) continue;
        (distinct[key] ||= []).push(value);
        // @ref LLP 0019.003#5-http-server — this field survives in raw
        // and distinct views only. Never call a prototype setter.
        if (key === "__proto__") continue;
        if (key === "set-cookie") (headers[key] ||= []).push(value);
        else if (!(key in headers)) headers[key] = value;
        else if (!Object.hasOwn(headers, key)) {
          // Inherited names such as constructor must become own data.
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
        this.emit("aborted");
        this._ac?.abort();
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
      if (err) this.errored = err;
      const close = () => {
        if (err) proc.nextTick(() => { if (this.listenerCount("error")) this.emit("error",err); });
        this._close();
      };
      // @ref LLP 0019.003#5-http-server — let the response close before
      // reporting an interrupted upload to its consumer.
      if (internal) proc.nextTick(close);
      else close();
      return this;
    }
  }

  // @ref LLP 0019.003#5-http-server — a pipelined request may have
  // replaced this one while an earlier response waited for output.
  function clearIncoming() {
    const parser = this.socket?.parser;
    if (parser?.incoming === this) parser.incoming = null;
  }

  function initIncoming(socket) {
    this.socket = socket;
    this.method = this.statusCode = this.statusMessage = null;
    this.url = "";
    this.headers = {};
    this.headersDistinct = Object.create(null);
    this.trailers = {};
    this.trailersDistinct = Object.create(null);
    this.rawHeaders = [];
    this.rawTrailers = [];
    this._consuming = this._dumped = this.complete = this.aborted = false;
    this.readableHighWaterMark = socket?.readableHighWaterMark ?? this.readableHighWaterMark;
  }
  function IncomingMessage(socket) {
    if (new.target === IncomingMessage || !new.target && this instanceof IncomingMessage) {
      Readable.call(this);
      initIncoming.call(this,socket);
      return this;
    }
    return Reflect.construct(IncomingImpl, [socket], new.target || IncomingMessage);
  }
  Object.setPrototypeOf(IncomingMessage, Readable);
  IncomingMessage.prototype = IncomingImpl.prototype;
  Object.defineProperty(IncomingMessage.prototype, "constructor", {value:IncomingMessage});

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
  function headerPairs(pairs,unique,trailer = false) {
    const out = [];
    for (const [name,value] of pairs) {
      validateHeaderName(name, trailer ? "Trailer name" : "Header name");
      const key = name.toLowerCase();
      const values = Array.isArray(value) ? value : [value];
      const join = key === "cookie" || unique?.has(key);
      const parts = [];
      for (const item of values) {
        if (item === undefined) validateHeaderValue(name,item);
        const text = String(item);
        validateHeaderValue(name,text,trailer ? "trailer" : "header");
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
  // @ref LLP 0019.003#52-http-client — the parser stores the limit in
  // name/value slots. A nonpositive pair count disables the field limit.
  function headerCount(message) {
    const value = message.maxHeadersCount;
    return typeof value === "number" ? Math.max(0, (value << 1) >> 1) : 1000;
  }
  ctx.httpHeaders = {headerList,headerPairs,uniqueHeaders,headerCount,methods,token,invalid};

  function bodyBytes(chunk, encoding) {
    if (typeof chunk === "string") return Buffer.from(chunk,encoding);
    if (chunk instanceof Uint8Array) return chunk;
    if (chunk === null) throw error("ERR_STREAM_NULL_VALUES","May not write null values to stream",TypeError);
    throw ctx.argumentTypeError("chunk","string or an instance of Buffer or Uint8Array",chunk);
  }
  function writeError(msg, callback) {
    const err = msg.writableEnded ?
      error("ERR_STREAM_WRITE_AFTER_END","write after end") :
      error("ERR_STREAM_DESTROYED","Cannot call write after a stream was destroyed");
    const report = !msg.destroyed;
    proc.nextTick(() => {
      if (callback) callback(err);
      if (report) msg.emit("error",err);
    });
    return false;
  }

  // @ref LLP 0019.003#5-http-server — preserve the fast path when the
  // application leaves socket.write alone. A wrapper delegates each part
  // to the HTTP socket. Only bytes it actually forwards enter the body.
  const directWrites = new WeakSet();
  let forwarding;
  function forwardWrite(socket, data, encoding, callback) {
    const call = forwarding;
    if (!call || call.socket !== socket)
      throw error("ERR_NOT_IMPLEMENTED", "Raw writes on HTTP sockets are unsupported");
    if (typeof encoding === "function") { callback = encoding; encoding = undefined; }
    const bytes = bodyBytes(data,encoding || undefined);
    if (call.used + bytes.length > call.limit)
      throw error("ERR_HTTP_CONTENT_LENGTH_MISMATCH", "HTTP socket wrapper expanded a framed write");
    if (bytes.length) call.parts.push(bytes);
    call.used += bytes.length;
    if (typeof callback === "function" && callback !== noop) call.callbacks.push(callback);
    socket.bytesWritten += bytes.length;
    if (socket.writableCorked) socket.writableLength += bytes.length;
    if (call.used + call.pending >= socket.writableHighWaterMark) socket.writableNeedDrain = true;
    return !socket.writableNeedDrain;
  }
  function noop() {}
  function ordered(callbacks) {
    if (callbacks.length < 2) return callbacks[0];
    return err => { for (const callback of callbacks) callback(err); };
  }
  // Hyper still owns framing. Validate at known offsets, never by looking
  // for delimiters inside the payload. A wrapper can replace body bytes
  // without changing the advertised content length or chunk boundaries.
  function writeWrapped(res, item, write) {
    try {
      forwardFrame(res,item,write);
    } catch (err) {
      // An incomplete frame cannot be followed by a fresh response.
      // Release the pending channel even if the wrapper threw on EOF.
      res._finishing = false;
      res.destroy();
      throw err;
    }
  }
  function forwardFrame(res, item, write) {
    const socket = res.socket;
    const previous = forwarding;
    if (previous?.socket === socket)
      throw error("ERR_NOT_IMPLEMENTED","Reentrant HTTP socket writes are unsupported");
    const call = {socket,parts:[],callbacks:[],limit:item.size,used:0,pending:socket.writableLength};
    const body = item.bytes;
    const info = item.information;
    let prefix = item.head || "", suffix = "";
    const chunked = res.chunkedEncoding && body?.length;
    if (info) {
      prefix = "HTTP/1.1 " + info.status + " " + info.reason + "\r\n" +
        info.pairs.map(([name,value]) => name + ": " + value + "\r\n").join("") + "\r\n";
    } else if (chunked) {
      prefix += body.length.toString(16) + "\r\n";
      suffix = "\r\n";
    }
    forwarding = call;
    const cork = !info && (item.ending || body?.length && !socket.writableCorked && !item.segments);
    try {
      if (cork) socket.cork();
      const callback = item.callback || noop;
      let ready;
      if (info || item.last || !body?.length) {
        ready = write.call(socket,prefix,info ? "ascii" : "latin1",callback);
      } else if (chunked) {
        write.call(socket,prefix.slice(0,-2),"latin1",null);
        write.call(socket,Buffer.from("\r\n"),null,null);
        if (item.segments) {
          for (const part of item.segments) write.call(socket,part.data,part.encoding,null);
        } else write.call(socket,item.data,item.encoding,null);
        ready = write.call(socket,Buffer.from("\r\n"),null,callback);
      } else {
        const enc = item.encoding;
        if (prefix && typeof item.data === "string" && (!enc || enc === "latin1" || enc === "utf8") &&
            (enc === "latin1" || !/[^\x00-\x7f]/.test(prefix))) {
          ready = write.call(socket,prefix + item.data,enc,callback);
        } else {
          if (prefix) write.call(socket,prefix,"latin1",null);
          ready = write.call(socket,item.data,enc,callback);
        }
      }
      if (ready === false && !res.writableEnded) res.writableNeedDrain = true;
    } finally {
      forwarding = previous;
      if (cork) socket.uncork();
    }
    if (call.used !== item.size)
      throw error("ERR_HTTP_CONTENT_LENGTH_MISMATCH","HTTP socket wrapper did not forward a complete write");
    const frame = call.parts.length === 1 && Buffer.isBuffer(call.parts[0]) ?
      call.parts[0] : Buffer.concat(call.parts,call.used);
    const end = frame.length - suffix.length;
    if (frame.toString("latin1",0,prefix.length) !== prefix || frame.toString("latin1",end) !== suffix)
      throw error("ERR_NOT_IMPLEMENTED","HTTP socket wrapper changed the response framing");
    if (body?.length) item.bytes = frame.subarray(prefix.length,end);
    item.callback = ordered(call.callbacks);
  }

  const bodyLength = Symbol("bodyLength");
  const sentComplete = Symbol("sentComplete");
  function initOutgoing(msg) {
    Object.defineProperty(msg,"writable",{value:true, writable:true, configurable:true, enumerable:true});
    // Writable already initialized the completion and backpressure flags.
    msg.headersSent = false;
    msg._header = null;
    msg._headers = Object.create(null);
    msg._names = Object.create(null);
    msg._queue = [];
    msg._nextWrite = 0;
    msg.outputSize = 0;
    msg._hasBody = true;
    msg.strictContentLength = false;
    msg._contentLength = null;
    msg[bodyLength] = 0;
    msg._endCallbacks = [];
  }
  class OutgoingImpl extends Writable {
    constructor(options) {
      super(options);
      initOutgoing(this);
    }
    get finished() { return this.writableEnded; }
    // @ref LLP 0019.003#5-http-server — compare encoded bytes. Reject
    // a failed write before charging it so the caller can finish correctly.
    _countBody(length, final) {
      const actual = this[bodyLength] + length;
      const expected = this._contentLength;
      if (expected != null && this._hasBody && !this.chunkedEncoding &&
          !this.hasHeader("transfer-encoding") && (final ? actual !== expected : actual > expected))
        throw error("ERR_HTTP_CONTENT_LENGTH_MISMATCH", "Response body's content-length of " + actual +
          " byte(s) does not match the content-length of " + expected + " byte(s) set in header");
      this[bodyLength] = actual;
    }
    // @ref LLP 0019.003#5-http-server — snapshot values when addTrailers is
    // called. A later call replaces the pending fields, even after writeHead.
    addTrailers(headers) {
      const entries = Array.isArray(headers) ? headerList(headers) : Object.entries(headers);
      this._trailerPairs = headerPairs(entries,this._server?._uniqueHeaders || this._uniqueHeaders,true);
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
      if (this._header || this.headersSent) throw error("ERR_HTTP_HEADERS_SENT","Cannot set headers after they are sent to the client");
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
      const keys = this.getHeaderNames();
      if (!keys.length) return keys;
      return headerPairs(keys.map(key => [this._names[key],this._headers[key]]),unique);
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
    _implicitHeader() {
      throw error("ERR_METHOD_NOT_IMPLEMENTED", "The _implicitHeader() method is not implemented");
    }
    cork() {
      this.writableCorked++;
      this.socket?.cork?.();
    }
    uncork() {
      if (!this.writableCorked) return;
      this.writableCorked--;
      this.socket?.uncork?.();
      if (!this.writableCorked) {
        this._flushChunk();
        this._flushOutput();
      }
    }
    flushHeaders() {
      if (this.destroyed || this.writableEnded) return;
      if (!this.headersSent) this._implicitHeader();
      // An assigned stream observes each explicit flush as a write,
      // even when the header was already sent. Hyper only needs the head.
      if (this._id === undefined || !this._headerQueued)
        this._output(Buffer.alloc(0));
    }
    write(chunk, encoding, callback) {
      if (typeof encoding === "function") { callback = encoding; encoding = null; }
      const bytes = bodyBytes(chunk, encoding || undefined);
      if (this.writableEnded || this.destroyed) return writeError(this, callback);
      if (this.strictContentLength) this._countBody(bytes.length, false);
      return this._writeBody(bytes, callback, chunk, encoding);
    }
    _writeBody(bytes, callback, data, encoding, ending) {
      if (!this.headersSent) this._implicitHeader();
      if (!this._hasBody && this._rejectBody)
        throw error("ERR_HTTP_BODY_NOT_ALLOWED","Adding content for this request method or response status is not allowed.");
      // Once the first chunk has carried the head, an explicit cork
      // groups later data under one size line. Retain the original
      // arguments for socket wrappers and the callbacks in write order.
      if (this.chunkedEncoding && this.writableCorked && this._headerQueued && bytes.length) {
        const group = this._chunkGroup ??= {parts:[],callbacks:[],length:0};
        if (this.outputSize + bytes.length > 4194304 ||
            group.parts.length + this._queue.length - this._nextWrite >= (this._blocked ? 1024 : 65536))
          return this._overflow();
        group.parts.push({bytes,data,encoding});
        if (callback) group.callbacks.push(callback);
        group.length += bytes.length;
        this.outputSize += bytes.length;
        this.writableLength += bytes.length;
        if (this.writableLength >= this.writableHighWaterMark) this.writableNeedDrain = true;
        return !this.writableNeedDrain;
      }
      return this._output(this._hasBody ? bytes : Buffer.alloc(0), callback, undefined, data, encoding, undefined, ending);
    }
    _overflow() {
      this.destroy();
      throw error("ERR_STREAM_BUFFER_FULL", "Wait for drain before writing more data");
    }
    _flushChunk() {
      const group = this._chunkGroup;
      if (!group) return;
      this._chunkGroup = undefined;
      this.writableLength -= group.length;
      this.outputSize -= group.length;
      const bytes = group.parts.length === 1 ? group.parts[0].bytes :
        Buffer.concat(group.parts.map(part => part.bytes),group.length);
      this._output(bytes,ordered(group.callbacks),undefined,bytes,undefined,group.parts);
    }
    // @ref LLP 0019.003#5-http-server — count bytes until the transport
    // accepts them. A full native channel can also stall a small write.
    _chargeSocket(size) {
      if (!this._transport) return;
      if (this._transport._response === this) this._transport.bytesWritten += size;
      else this._waitingBytes = (this._waitingBytes || 0) + size;
    }
    _output(bytes, callback, information, data, encoding, segments, ending) {
      const head = !information && !this._headerQueued && this._header;
      let size = information ? information.size : bytes.length;
      if (!information) {
        if (size && this.chunkedEncoding) size += size.toString(16).length + 4;
        if (!this._headerQueued) size += this._header?.length || 0;
        this._headerQueued = true;
      }
      const item = {bytes, callback, size, information};
      const write = this._transport?.write;
      const wrapped = write && !directWrites.has(write);
      if (wrapped) {
        Object.assign(item,{head,data,encoding,segments,ending});
        if (this.socket) writeWrapped(this,item,write);
        else {
          this._awaitSocket = true;
          item.awaitWrite = true;
        }
      }
      this.writableLength += size;
      if (this.writableLength >= this.writableHighWaterMark) this.writableNeedDrain = true;
      // A callback for the pending reservation can enqueue another
      // write. It must follow everything already waiting for that slot.
      const queued = this._queue.length - this._nextWrite;
      // @ref LLP 0019.003#5-http-server — let the worker finish its
      // handoff callback before a one-shot reply can solicit another
      // connection. Explicit flushes and streamed writes stay immediate.
      if (!queued && !information && !this.writableCorked && !this._blocked &&
          this._endBytes !== undefined && !this._headerSent && size <= 4194304 &&
          ctx.isAdoptedHttp?.(this._transport)) {
        this._blocked = true;
        proc.nextTick(() => {
          this._blocked = false;
          this._flushOutput();
        });
      }
      if (queued || this.writableCorked || this._blocked || this._awaitSocket || (this._id === undefined && !this.socket)) {
        // @ref LLP 0019.003#5-http-server — a burst can fill the channel
        // before the first acknowledgement. Bound each batch by bytes and
        // entries, preserving callback and informational response boundaries.
        const tail = this._queue[this._queue.length - 1];
        const batch = !wrapped && this._blocked && queued && this._id !== undefined && this._headerSent &&
          !callback && !information && bytes.length && !tail.callback && !tail.information &&
          tail.bytes.length && tail.size + size <= 65536 && (tail.parts?.length ?? 1) < 64;
        if (this.outputSize + size > 4194304 || (!batch && queued >= (this._blocked ? 1024 : 65536)))
          return this._overflow();
        if (batch) {
          (tail.parts ??= [tail.bytes]).push(bytes);
          tail.size += size;
        } else this._queue.push(item);
        this.outputSize += size;
        if (!wrapped) this._chargeSocket(size);
      } else {
        if (!wrapped) this._chargeSocket(size);
        this._dispatch(item);
      }
      return !this.writableNeedDrain && !this.destroyed;
    }
    _dispatch(item) {
      if (this._id === undefined) return this._writeAssigned(item);
      const {information} = item;
      const bytes = item.parts ? Buffer.concat(item.parts) : item.bytes;
      let ack = true;
      if (information) {
        const {status, reason, pairs} = information;
        ack = host.httpSrvRespHead(this._id, status, reason, pairs, false);
      } else if (!this._headerSent) ack = this._sendHead(bytes);
      else if (bytes.length) {
        if (this._corkedHead && this.writableLength > 65536) this._releaseHead(true);
        ack = host.httpSrvRespChunk(this._id, bytes);
      }
      // A rejected write can beat the transport's disconnect event.
      // Use the same teardown so an active upload sees the reset once.
      if (ack === false) return ctx.httpClientClosed(this._id);
      if (this.socket?.timeout) this.socket._touch();
      if (ack === true) {
        const held = this._corkedHead;
        if (held) {
          held.size += item.size;
          if (item.callback) held.callbacks.push(item.callback);
          // Empty writes can enqueue callbacks without using channel slots.
          if (held.callbacks.length >= 1024) this._releaseHead(true);
        } else if (!this[sentComplete] || item.callback || ctx.asyncTracking?.()) {
          // A complete end() resets the charge synchronously in _finish.
          // Preserve the tick for socket callbacks and async hook observers.
          proc.nextTick(() => this._accepted(item));
        }
        return;
      }
      this._blocked = this.writableNeedDrain = true;
      if (this._corkedHead) this._releaseHead(true);
      ack.then(ok => {
        if (this.destroyed) return;
        if (!ok) return ctx.httpClientClosed(this._id);
        this.socket?._touch();
        this._blocked = false;
        this._accepted(item);
        this._flushOutput();
      });
    }
    _accepted(item, err) {
      this.writableLength = Math.max(0, this.writableLength - item.size);
      if (err) this._writeFailure ??= err;
      if (item.callback) item.callback(err);
      if (err) this.destroy(err);
      else this._maybeDrain();
    }
    _maybeDrain() {
      const socket = this.socket;
      if (socket?._response === this && !this.writableLength && socket.writableNeedDrain) {
        socket.writableNeedDrain = false;
        socket.emit("drain");
      }
      if (!this.destroyed && !this.writableEnded && !this._blocked &&
          this.writableNeedDrain && !this.writableLength && this._nextWrite === this._queue.length) {
        this.writableNeedDrain = false;
        this.emit("drain");
      }
    }
    _flushOutput() {
      if (this._awaitSocket || (this._id === undefined && !this.socket)) return;
      while (!this._blocked && !this.writableCorked && !this.destroyed && this._nextWrite < this._queue.length) {
        const item = this._queue[this._nextWrite];
        this._queue[this._nextWrite++] = null;
        this.outputSize -= item.size;
        if (item.awaitWrite) {
          const write = this.socket.write;
          if (directWrites.has(write)) this._chargeSocket(item.size);
          else writeWrapped(this,item,write);
        }
        this._dispatch(item);
      }
      if (this._nextWrite === this._queue.length) this._nextWrite = this._queue.length = 0;
      else if (this._nextWrite > 1024 && this._nextWrite * 2 >= this._queue.length) {
        this._queue = this._queue.slice(this._nextWrite);
        this._nextWrite = 0;
      }
      if (this.writableEnded && !this._blocked && !this._queue.length && !this.destroyed && !this._finishing) {
        this._finishing = true;
        this._finish();
      }
    }
    // A user-assigned Writable has no Hyper request. Coalesce its first
    // body bytes with the status line, preserving the body's encoding.
    _writeAssigned(item) {
      const {bytes} = item;
      if (item.information) return this._writeFrame(item, bytes);
      const head = !this._headerSent && this._header;
      this._headerSent = true;
      const parts = head ? [Buffer.from(head,"latin1")] : [];
      if (this.chunkedEncoding && bytes.length)
        parts.push(Buffer.from(bytes.length.toString(16) + "\r\n"), bytes, Buffer.from("\r\n"));
      else parts.push(bytes);
      const frame = parts.length === 1 ? parts[0] : Buffer.concat(parts);
      this._writeFrame(item, frame);
    }
    _writeFrame(item, frame) {
      if (!this.socket.write(frame, err => this._accepted(item, err))) {
        this._blocked = this.writableNeedDrain = true;
        this.socket.once("drain", () => {
          this._blocked = false;
          this._flushOutput();
          this._maybeDrain();
        });
      }
    }
    end(chunk, encoding, callback) {
      if (typeof chunk === "function") { callback = chunk; chunk = undefined; }
      if (typeof encoding === "function") { callback = encoding; encoding = undefined; }
      if (this.writableEnded || this.destroyed) {
        if (this.destroyed && !this.writableFinished) {
          if (callback) proc.nextTick(callback, this._writeFailure || error("ERR_STREAM_DESTROYED", "Cannot call end after a stream was destroyed"));
        } else if (chunk != null) writeError(this, callback);
        else if (callback) {
          if (this.writableFinished) proc.nextTick(callback, error("ERR_STREAM_ALREADY_FINISHED","Cannot call end after a stream was finished"));
          else this._endCallbacks.push(callback);
        }
        return this;
      }
      const bytes = chunk == null ? null : bodyBytes(chunk, encoding);
      if (this.strictContentLength && bytes) this._countBody(bytes.length, true);
      if (callback) this._endCallbacks.push(callback);
      if (!this._headerQueued) this._endBytes = bytes?.length ?? 0;
      if (bytes) this._writeBody(bytes,undefined,chunk,encoding ?? null,true);
      else if (!this._headerQueued) this.flushHeaders();
      if (this.strictContentLength) this._countBody(0, true);
      if (this.destroyed) return this;
      this.writableEnded = true;
      this.writableNeedDrain = false;
      while (this.writableCorked) this.uncork();
      this._flushOutput();
      return this;
    }
    _finish() {
      if (this._id !== undefined) {
        const tail = this.chunkedEncoding ? "0\r\n" + this._trailerBlock() + "\r\n" : "";
        const write = this.socket?.write;
        let finishWrite;
        if (write && !directWrites.has(write) && (tail || this._endBytes !== 0 && this._hasBody)) {
          const item = {head:tail,size:tail.length,last:true};
          writeWrapped(this,item,write);
          finishWrite = item.callback;
        } else if (tail) this._chargeSocket(tail.length);
        if (!this[sentComplete])
          host.httpSrvRespEnd(this._id, this.chunkedEncoding ? this._trailerPairs : undefined);
        if (this._corkedHead) this._releaseHead(false);
        if (finishWrite) proc.nextTick(finishWrite);
        this.writableNeedDrain = false;
        // All reservations have completed. A write callback can still
        // be queued for the next tick, but no bytes are outstanding.
        this.writableLength = 0;
        if (this._transport && this._transport._response !== this) {
          this._finishPending = true;
          return;
        }
        this._complete();
        this._transport?._detach(this);
        return;
      }
      const end = this.chunkedEncoding ? "0\r\n" + this._trailerBlock() + "\r\n" : "";
      this.socket.write(end, "latin1", err => {
        if (err) {
          this._writeFailure ??= err;
          this.destroy(err);
        }
        else if (!this.destroyed) this._emitFinish();
      });
    }
    _emitFinish() {
      this.writableFinished = true;
      this.writableNeedDrain = false;
      if (this._endCallbacks.length) for (const cb of this._endCallbacks.splice(0)) cb.call(this,null);
      if (this._server) this.req._dump();
      if (this._server && finished.hasSubscribers) finished.publish({
        request:this.req, response:this, server:this._server, socket:this.req.socket,
      });
      if (this._id !== undefined) {
        this.socket = null;
        const req = this.req;
        if (req.readableEnded) clearIncoming.call(req);
        else if (req.socket?.parser?.incoming === req) req.on("end", clearIncoming);
      }
      this.emit("finish");
    }
    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this.errored = err;
      this._chunkGroup = undefined;
      this._nextWrite = this._queue.length = this.outputSize = this.writableLength = 0;
      if (this._corkedHead) this._releaseHead(false);
      if (this._id !== undefined) {
        if (!this._finishing) {
          this._transport?._detach(this);
          // httpSrvRespAbort already closes the transport. A bodyless
          // request can still be awaiting its completion tick. Closing
          // its socket here would discard other requests in the pipeline.
          if (this.req.complete || this.req._uploadId === undefined) this.req._cancelBody = undefined;
          if (!this.req.destroyed) this.req.destroy();
          host.httpSrvRespAbort(this._id);
          this._done();
        }
      } else this.socket?.destroy(err);
      proc.nextTick(() => {
        if (this.closed) return;
        if (err) for (const cb of this._endCallbacks.splice(0)) cb.call(this,err);
        this.closed = true;
        this.emit("close");
      });
      return this;
    }
  }

  function OutgoingMessage(options) {
    if (!new.target && this instanceof OutgoingMessage) {
      Writable.call(this, options);
      initOutgoing(this);
      return this;
    }
    return Reflect.construct(OutgoingImpl, [options], new.target || OutgoingMessage);
  }
  Object.setPrototypeOf(OutgoingMessage, Writable);
  OutgoingMessage.prototype = OutgoingImpl.prototype;
  Object.defineProperty(OutgoingMessage.prototype, "constructor", {value:OutgoingMessage});

  const defaultHasHeader = OutgoingImpl.prototype.hasHeader;
  function initResponse(res, req, options) {
    res.req = req;
    res.socket = null;
    res.statusCode = 200;
    res.sendDate = true;
    res._hasBody = req.method !== "HEAD";
    res._rejectBody = !!options?.rejectNonStandardBodyWrites;
  }
  class ServerResponseImpl extends OutgoingMessage {
    [EventEmitter.captureRejectionSymbol](err) {
      this.socket?.destroy(err);
      this.destroy();
    }
    constructor(req, options) {
      super({highWaterMark: options?.highWaterMark});
      initResponse(this, req, options);
    }
    assignSocket(socket) {
      if (this.socket || socket._httpMessage) throw error("ERR_HTTP_SOCKET_ASSIGNED", "Socket already assigned");
      socket._httpMessage = this;
      this.socket = socket;
      this.emit("socket", socket);
      this._flushOutput();
    }
    detachSocket(socket) {
      if (socket !== this.socket || socket._httpMessage !== this) return;
      socket._httpMessage = null;
      this.socket = null;
    }
    _implicitHeader() {
      this.writeHead(this.statusCode);
    }
    // @ref LLP 0019.003#5-http-server — interims use the normal write
    // queue without committing the final status, fields or body length.
    writeInformation(status, headers, callback) {
      this._checkHeaders("write");
      if (typeof status !== "number") throw ctx.argumentTypeError("statusCode","number",status);
      if (!Number.isInteger(status) || status < 100 || status > 199)
        throw error("ERR_OUT_OF_RANGE","The value of statusCode must be an integer from 100 through 199",RangeError);
      if (status === 101)
        throw error("ERR_HTTP_INVALID_STATUS_CODE","Invalid status code: 101",RangeError);
      if (headers != null && typeof headers !== "object")
        throw ctx.argumentTypeError("headers","object",headers);
      const fields = Array.isArray(headers) ? headerList(headers) : Object.entries(headers ?? {});
      const pairs = [];
      const reason = STATUS_CODES[status] || "unknown";
      let size = 17 + reason.length;
      for (const entry of fields) {
        const name = entry[0], value = entry[1];
        validateHeaderName(name);
        if (value === undefined) validateHeaderValue(name,value);
        const text = String(value);
        validateHeaderValue(name,text);
        pairs.push([name,text]);
        size += name.length + text.length + 4;
      }
      let bytes;
      if (this._id === undefined) {
        const lines = pairs.map(([k,v]) => k + ": " + v + "\r\n").join("");
        bytes = Buffer.from("HTTP/1.1 " + status + " " + reason + "\r\n" + lines + "\r\n","latin1");
      }
      return this._output(bytes, callback, {status,reason,pairs,size});
    }
    writeContinue(callback) {
      this.writeInformation(100, null, callback);
      this._sent100 = true;
    }
    writeProcessing(callback) {
      this.writeInformation(102, null, callback);
    }
    writeEarlyHints(hints, callback) {
      if (!hints || typeof hints !== "object" || Array.isArray(hints))
        throw ctx.argumentTypeError("hints","object",hints);
      const link = hints.link;
      if (link == null) return;
      const links = Array.isArray(link) ? link : [link];
      if (!links.length) return;
      const values = [];
      for (const value of links) {
        if (typeof value !== "string" ||
            !/^<[^>\r\n]*>(?:\s*;\s*[^;"\s]+(?:="[^;"\s]*")?)*$/.test(value))
          throw error("ERR_INVALID_ARG_VALUE","Invalid early hint link",TypeError);
        values.push(value);
      }
      const headers = Object.create(null);
      headers.Link = values.join(", ");
      for (const key of Object.keys(hints)) if (key !== "link") headers[key] = hints[key];
      this.writeInformation(103, headers, callback);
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
      // @ref LLP 0019.003#5-http-server — decide framing from the
      // committed fields. An empty array value emits no pairs but still
      // counts as a field. Preserve subclass lookups.
      const empty = !pairs.length && this.hasHeader === defaultHasHeader &&
        !Object.getOwnPropertyNames(this._headers).length;
      if ((empty || !this.hasHeader("date")) && this.sendDate !== false) pairs.push(["Date", httpDate()]);
      this._hasBody = this.req.method !== "HEAD" && status !== 204 && status !== 304;
      const length = !empty && this.hasHeader("content-length");
      const transfer = !empty && this.hasHeader("transfer-encoding");
      const trailer = !empty && this.hasHeader("trailer");
      const implicit = this._hasBody && !length && !transfer;
      const knownLength = implicit && !this._removedLength && this._endBytes !== undefined && !trailer;
      this._closeDelimited = implicit && !knownLength && this._removedTransfer && this.req.httpVersionMinor === 1;
      // @ref LLP 0019.003#5-http-server — advertise the per-socket
      // request limit and omit keep-alive hints on the final reply.
      if (this._server && !this._removedConnection && (empty || !this.hasHeader("connection"))) {
        const {keepAliveTimeout:idle, maxRequestsPerSocket:max} = this._server;
        const requested = this.req.headers.connection;
        const close = this._closeDelimited || this._expectContinue && !this._sent100 ||
          this.req.httpVersionMinor === 0 && !/\bkeep-alive\b/i.test(requested) ||
          requested !== undefined && /(?:^|,)\s*close\s*(?:,|$)/i.test(requested) ||
          (status === 204 || status === 304) && /\bchunked\b/i.test(this.getHeader("transfer-encoding"));
        this._lastAllowed = !close && max > 0 && this._requestNumber >= max;
        pairs.push(["Connection", close || this._lastAllowed ? "close" : "keep-alive"]);
        if (!close && !this._lastAllowed && idle > 0 && (empty || !this.hasHeader("keep-alive"))) {
          const limit = max > 0 ? ", max=" + max : "";
          pairs.push(["Keep-Alive", "timeout=" + Math.floor(idle / 1000) + limit]);
        }
      }
      if (trailer && (this._closeDelimited || !this._hasBody || length ||
          transfer && !/\bchunked\b/i.test(this.getHeader("transfer-encoding")))) {
        throw error("ERR_HTTP_TRAILER_INVALID", "Trailers are invalid with this transfer encoding");
      }
      if (knownLength) pairs.push(["Content-Length", String(this._endBytes)]);
      if (length) this._contentLength = Number(this.getHeader("content-length"));
      else if (knownLength) this._contentLength = this._endBytes;
      this.chunkedEncoding = this._hasBody && this.req.httpVersionMinor !== 0 &&
        !this._closeDelimited && !knownLength && !length &&
        (!transfer || /\bchunked\b/i.test(this.getHeader("transfer-encoding")));
      if (this._id === undefined) {
        // A user-created response can write to an assigned Writable. It
        // has no transport ID and must never enter the Hyper operations.
        if (!this._server && (empty || !this.hasHeader("connection"))) pairs.push(["Connection", "close"]);
        // The last allowed reply advertises close. Keep the writable
        // side for 503 replies to requests already in the pipeline.
        this._closeAfterReply = this._closeDelimited || !this._lastAllowed &&
          pairs.some(([name,value]) => name.toLowerCase() === "connection" && /(?:^|,)\s*close\s*(?:,|$)/i.test(value));
      } else {
        this._pendingHead = {status, message:this.statusMessage, pairs};
      }
      // @ref LLP 0019.003#5-http-server — middleware tests _header before
      // invoking _implicitHeader. Keep the snapshot after Hyper takes the head.
      const framing = this.chunkedEncoding && !transfer
        ? "Transfer-Encoding: chunked\r\n" : "";
      const lines = new Array(pairs.length);
      const block = "HTTP/1.1 " + status + " " + this.statusMessage + "\r\n";
      for (let i = 0; i < pairs.length; i++) {
        const pair = pairs[i];
        lines[i] = pair[0] + ": " + pair[1] + "\r\n";
      }
      this._header = block + lines.join("") + framing + "\r\n";
      this.headersSent = true;
      return this;
    }
    // @ref LLP 0019.003#5-http-server — release the byte charge on
    // uncork. Run drain and the batch's callbacks on the following tick.
    // end() already published the head with EOF. An abort discards it.
    _releaseHead(publish) {
      const {socket,size,callbacks} = this._corkedHead;
      this._corkedHead = null;
      this.writableLength = Math.max(0,this.writableLength - size);
      if (publish && !host.httpSrvRespChunk(this._id)) ctx.httpClientClosed(this._id);
      socket.uncork();
      if (this.writableNeedDrain || callbacks.length) {
        const err = this.destroyed ? this.errored ||
          error("ERR_STREAM_DESTROYED","Cannot call write after a stream was destroyed") : undefined;
        proc.nextTick(() => {
          this._maybeDrain();
          for (const cb of callbacks) cb(err);
        });
      }
    }
    // @ref LLP 0019.003#5-http-server — writeHead commits the fields.
    // The first write, end or explicit flush publishes them to the peer.
    _sendHead(first) {
      this._headerSent = true;
      const {status,message,pairs} = this._pendingHead;
      this._pendingHead = null;
      // Give an already resumed upload its first read before publishing an
      // early response. A paused reader remains in control of its demand.
      if (!this.req.complete && this.req._uploadId !== undefined) {
        if (this.req.readableFlowing) this.req.read(0);
        else if (this._endBytes !== undefined && !this.req._consuming &&
            !this.req.headers.expect && this.req.readableHighWaterMark > 0) this.req._requestRead();
      }
      if (this._lastAllowed) this._transport._exhausted = true;
      // The first end() can commit a short prefix before the implicit
      // head reveals its declared length. A second end() may complete it.
      const complete = this._endBytes !== undefined && !this.chunkedEncoding &&
        !(this.strictContentLength && this._hasBody && this._endBytes < this._contentLength);
      if (this.chunkedEncoding && first?.length && this.writableLength <= 65536 &&
          this.socket && !this.socket.writableCorked) {
        this._corkedHead = {socket:this.socket,size:0,callbacks:[]};
        this.socket.cork();
        if (!this.writableEnded && this._endBytes === undefined)
          proc.nextTick(() => { if (this._corkedHead) this._releaseHead(true); });
      }
      const ack = host.httpSrvRespHead(this._id, status, message, pairs, this._hasBody,
        this._hasBody && first?.length ? first : undefined, complete,
        this._lastAllowed, this.chunkedEncoding, this._closeDelimited, this._expectContinue && !this._sent100,
        !!this._corkedHead);
      if (complete && ack === true) this[sentComplete] = true;
      return ack;
    }
    _complete() {
      this._finishPending = false;
      this._done();
      // A close-delimited response ends the socket even when the application
      // removed the Connection field.
      if (this.socket && (this._closeDelimited ||
          this.req.httpVersionMinor === 0 && !/\bkeep-alive\b/i.test(this.req.headers.connection))) {
        this.socket.writableEnded = true;
        this.socket.writable = false;
      }
      proc.nextTick(() => {
        this._emitFinish();
        proc.nextTick(() => {
          if (this.closed) return;
          this.closed = this.destroyed = true;
          this.emit("close");
        });
      });
    }
  }

  // @ref LLP 0019.003#5-http-server — support util.inherits subclasses that initialize in place.
  function ServerResponse(req, options) {
    if (new.target === ServerResponse || !new.target && this instanceof ServerResponse) {
      OutgoingMessage.call(this, {highWaterMark: options?.highWaterMark});
      initResponse(this, req, options);
      return this;
    }
    return Reflect.construct(ServerResponseImpl, [req, options], new.target || ServerResponse);
  }
  Object.setPrototypeOf(ServerResponse, OutgoingMessage);
  ServerResponse.prototype = ServerResponseImpl.prototype;
  Object.defineProperty(ServerResponse.prototype, "constructor", {value:ServerResponse});

  ctx.httpMessages = {
    METHODS, STATUS_CODES, validateHeaderName, validateHeaderValue,
    IncomingMessage, OutgoingMessage, ServerResponse, directWrites, forwardWrite,
  };
}
