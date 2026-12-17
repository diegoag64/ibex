// WHATWG Fetch Standard `Request` and `Response` (`LLP 0010` Tier 2 `web-fetch`).
//
// Always installed alongside real `ReadableStream`, `Headers`, `Blob`, `File`, and `FormData`
// so `Response.body` / `Request.body` are ALWAYS real `ReadableStream`s when present, `clone()`
// uses `tee()`, and `blob()`/`formData()`/`bytes()`/`arrayBuffer()`/`text()`/`json()` all work.
//
// @ref LLP 0010#layer-2-spec-closed-modular-opt-in-web-core-cratesibex-web-core — Tier 2 Request & Response

export function init(bridge, coreInternal, dataInternal, streamsInternal) {
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — keep the native
  // Fetch family together even when the application installs a polyfill.
  const { Headers, Blob, ReadableStream } = globalThis;
  // @ref LLP 0019.003#47-node-and-web-streams — only the standalone host
  // opts into Node's additional BodyInit conversions.
  let iterableBody, takeUpload;
  const UTF8_ENC = new TextEncoder();
  const UTF8_DEC = new TextDecoder("utf-8");

  function blobBody(blob, contentType) {
    const store = dataInternal.blobGetBytes(blob);
    if (store instanceof dataInternal.BlobRanges) {
      return { stream: store.stream(), bytes: null, contentType, source: store };
    }
    return { stream: null, bytes: store.slice(), contentType };
  }

  function extractBody(object) {
    if (object === null || object === undefined) {
      return { stream: null, bytes: null, contentType: null };
    }
    if (streamsInternal.isReadableStream(object)) {
      return { stream: object, bytes: null, contentType: null };
    }
    if (dataInternal.blobIsBlob(object)) {
      return blobBody(object, object.type || null);
    }
    if (dataInternal.formDataIsFormData(object)) {
      const entries = dataInternal.formDataGetEntries(object);
      if (entries.some(row => row[1] && dataInternal.blobIsBlob(row[4]))) {
        // Ask the same encoder for the framing around empty payloads. Join
        // those ranges and the actual files without reading any file here.
        const files = [];
        for (const row of entries) {
          if (row[1]) {
            files.push(row[4]);
            row[4] = new Uint8Array(0);
          }
        }
        const [type, framing, ...offsets] = bridge.encodeMultipart(entries, true);
        const parts = [];
        let start = 0;
        for (let i = 0; i < files.length; i++) {
          parts.push(framing.subarray(start, offsets[i]), files[i]);
          start = offsets[i];
        }
        parts.push(framing.subarray(start));
        return blobBody(new Blob(parts), type);
      }
      const res = bridge.encodeMultipart(entries);
      return { stream: null, bytes: res[1], contentType: res[0] };
    }
    if (object instanceof URLSearchParams) {
      const bytes = UTF8_ENC.encode(object.toString());
      return {
        stream: null,
        bytes,
        contentType: "application/x-www-form-urlencoded;charset=UTF-8",
      };
    }
    if (object instanceof ArrayBuffer) {
      const bytes = new Uint8Array(object).slice();
      return { stream: null, bytes, contentType: null };
    }
    if (ArrayBuffer.isView(object)) {
      const bytes = new Uint8Array(object.buffer, object.byteOffset, object.byteLength).slice();
      return { stream: null, bytes, contentType: null };
    }
    if (iterableBody && (typeof object === "object" || typeof object === "function")) {
      const method = object[Symbol.asyncIterator];
      if (method != null) {
        return { stream: iterableBody(object, method), bytes: null, contentType: null };
      }
    }
    const bytes = UTF8_ENC.encode(String(object));
    return {
      stream: null,
      bytes,
      contentType: "text/plain;charset=UTF-8",
    };
  }

  function makeConsumedBodyStream() {
    const s = new ReadableStream({ start(c) { c.close(); } });
    s.getReader();
    return s;
  }

  async function consumeBodyBytes(stream, markUsed, isUsed) {
    if (isUsed()) {
      throw new TypeError("Body has already been consumed");
    }
    if (stream === null) {
      return new Uint8Array(0);
    }
    if (streamsInternal.isReadableStreamLocked(stream)) {
      throw new TypeError("Body stream is locked");
    }
    markUsed();
    const reader = stream.getReader();
    const chunks = [];
    let total = 0;
    while (true) {
      const res = await reader.read();
      if (res.done) break;
      const v = res.value;
      if (!ArrayBuffer.isView(v)) {
        throw new TypeError("Stream chunk must be a Uint8Array or ArrayBufferView");
      }
      const u8 = v instanceof Uint8Array ? v : new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
      chunks.push(u8);
      total += u8.byteLength;
    }
    if (chunks.length === 0) return new Uint8Array(0);
    if (chunks.length === 1) return chunks[0].slice();
    const out = new Uint8Array(total);
    let offset = 0;
    for (let i = 0; i < chunks.length; i++) {
      out.set(chunks[i], offset);
      offset += chunks[i].byteLength;
    }
    return out;
  }

  // Incremental UTF-8 text decoder for streamed bodies (handles multibyte codepoints split across chunks).
  async function consumeBodyText(stream, markUsed, isUsed) {
    if (isUsed()) {
      throw new TypeError("Body has already been consumed");
    }
    if (stream === null) {
      return "";
    }
    if (streamsInternal.isReadableStreamLocked(stream)) {
      throw new TypeError("Body stream is locked");
    }
    markUsed();
    const dec = new TextDecoder("utf-8");
    const reader = stream.getReader();
    let out = "";
    while (true) {
      const res = await reader.read();
      if (res.done) break;
      const v = res.value;
      if (!ArrayBuffer.isView(v)) {
        throw new TypeError("Stream chunk must be a Uint8Array or ArrayBufferView");
      }
      const u8 = v instanceof Uint8Array ? v : new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
      out += dec.decode(u8, { stream: true });
    }
    out += dec.decode();
    return out;
  }

  // Active host-backed wire-level streaming HTTP response bodies (`streamId -> state`).
  const activeHttpStreams = new Map();

  function detachStreamEntry(streamId) {
    const entry = activeHttpStreams.get(streamId);
    if (!entry) return null;
    entry.closed = true;
    if (entry.signal !== null && entry.abortHook !== null) {
      coreInternal.signalRemoveInternalHook(entry.signal, entry.abortHook);
      entry.signal = null;
      entry.abortHook = null;
    }
    activeHttpStreams.delete(streamId);
    return entry;
  }

  function createHostByteStream(streamId, signal) {
    return new ReadableStream({
      type: "bytes",
      start(controller) {
        const entry = { controller, closed: false, signal: null, abortHook: null };
        activeHttpStreams.set(streamId, entry);
        if (signal && coreInternal.signalIsAborted(signal)) {
          entry.closed = true;
          activeHttpStreams.delete(streamId);
          bridge.streamCancel(streamId, "aborted");
          controller.error(coreInternal.signalReason(signal));
          return;
        }
        if (signal) {
          const onAbort = () => {
            if (entry.closed) return;
            detachStreamEntry(streamId);
            bridge.streamCancel(streamId, "aborted");
            try { controller.error(coreInternal.signalReason(signal)); } catch (_) {}
          };
          entry.signal = signal;
          entry.abortHook = onAbort;
          coreInternal.signalAddInternalHook(signal, onAbort);
        }
      },
      pull(controller) {
        const entry = activeHttpStreams.get(streamId);
        if (!entry || entry.closed) return;
        const maxBytes = (controller.byobRequest && controller.byobRequest.view)
          ? Math.min(controller.byobRequest.view.byteLength, 16384)
          : 16384;
        bridge.streamPull(streamId, maxBytes);
      },
      cancel(reason) {
        detachStreamEntry(streamId);
        bridge.streamCancel(streamId, reason === undefined ? "" : String(reason));
      },
    });
  }

  function streamDeliverChunk(streamId, u8) {
    const entry = activeHttpStreams.get(streamId);
    if (!entry || entry.closed) return;
    if (u8.byteLength === 0) return;
    const ctrl = entry.controller;
    const byob = ctrl.byobRequest;
    if (byob && byob.view) {
      const view = byob.view;
      const n = Math.min(view.byteLength, u8.byteLength);
      view.set(u8.subarray(0, n));
      byob.respond(n);
      if (n < u8.byteLength) {
        ctrl.enqueue(u8.subarray(n));
      }
    } else {
      streamsInternal.byteEnqueueOwnedCtrl(ctrl, u8);
    }
  }

  function streamDeliverClose(streamId) {
    const entry = detachStreamEntry(streamId);
    if (!entry) return;
    try { entry.controller.close(); } catch (_) {}
  }

  function streamDeliverError(streamId, err) {
    const entry = detachStreamEntry(streamId);
    if (!entry) return;
    try { entry.controller.error(err); } catch (_) {}
  }

  async function parseFormDataBody(bytes, contentType) {
    const ct = contentType ? contentType.toLowerCase() : "";
    if (ct.startsWith("multipart/form-data")) {
      const raw = bridge.decodeMultipart(contentType, bytes);
      return dataInternal.formDataFromEntries(raw);
    }
    if (ct.startsWith("application/x-www-form-urlencoded")) {
      const raw = bridge.decodeUrlencoded(bytes);
      return dataInternal.formDataFromEntries(raw);
    }
    throw new TypeError("Could not parse content as FormData (unsupported Content-Type)");
  }

  let responseMakeInternal;
  let responseMakeStreaming;
  let responseTakeForServer;
  let responseIsResponse;

  class Response {
    #status = 200;
    #statusText = "";
    #headers;
    #url = "";
    #redirected = false;
    #type = "default";
    #body = null;
    #rawBytes = null;
    #hadBody = false;
    #bodyUsed = false;

    static {
      responseIsResponse = v => v !== null && typeof v === "object" && (#status in v);
      responseMakeInternal = (status, statusText, url, redirected, headerPairs, bodyBytesOrNull, respType) => {
        const r = new Response(null, { status: status === 0 ? 200 : status, statusText: statusText ?? "" });
        r.#status = status;
        r.#statusText = statusText ?? "";
        r.#url = url ?? "";
        r.#redirected = Boolean(redirected);
        r.#type = respType ?? "default";
        r.#headers = dataInternal.headersMakeImmutable(headerPairs ?? []);
        if (bodyBytesOrNull !== null && bodyBytesOrNull !== undefined && !bridge.isNullBodyStatus(status)) {
          if (streamsInternal.isReadableStream(bodyBytesOrNull)) {
            r.#body = bodyBytesOrNull;
            r.#hadBody = true;
            return r;
          }
          const u8 = bodyBytesOrNull instanceof Uint8Array
            ? bodyBytesOrNull.slice()
            : new Uint8Array(bodyBytesOrNull).slice();
          r.#rawBytes = u8;
          r.#hadBody = true;
        } else {
          r.#body = null;
          r.#rawBytes = null;
          r.#hadBody = false;
        }
        return r;
      };
      responseMakeStreaming = (streamId, status, statusText, url, redirected, headerPairs, respType, signal) => {
        const r = new Response(null, { status: status === 0 ? 200 : status, statusText: statusText ?? "" });
        r.#status = status;
        r.#statusText = statusText ?? "";
        r.#url = url ?? "";
        r.#redirected = Boolean(redirected);
        r.#type = respType ?? "default";
        r.#headers = dataInternal.headersMakeImmutable(headerPairs ?? []);
        if (!bridge.isNullBodyStatus(status)) {
          r.#body = createHostByteStream(streamId, signal ?? null);
          r.#hadBody = true;
        } else {
          r.#body = null;
          bridge.streamCancel(streamId, "null-body");
        }
        return r;
      };
      // @ref LLP 0019.002#2-pay-for-what-you-use-guarantees--upstream-change-ledger — zero-stream buffered/streaming Response extraction for Ibex.serve
      responseTakeForServer = (resp) => {
        if (!responseIsResponse(resp)) {
          throw new TypeError("Ibex.serve fetch handler must return a Response");
        }
        if (resp.#status === 0 || resp.#type === "error") {
          throw new TypeError("Cannot send an error Response (status 0)");
        }
        if (resp.bodyUsed) {
          throw new TypeError("Response body has already been used");
        }
        if (resp.#body !== null && streamsInternal.isReadableStreamLocked(resp.#body)) {
          throw new TypeError("Response body stream is locked");
        }
        const status = resp.#status;
        const statusText = resp.#statusText;
        const headers = dataInternal.headersGetRawEntries(resp.#headers);
        if (bridge.isNullBodyStatus(status) || (!resp.#hadBody && resp.#body === null && resp.#rawBytes === null)) {
          return { status, statusText, headers, rawBytes: null, stream: null };
        }
        if (resp.#body === null && resp.#rawBytes !== null) {
          resp.#bodyUsed = true;
          const rawBytes = resp.#rawBytes;
          resp.#rawBytes = null;
          return { status, statusText, headers, rawBytes, stream: null };
        }
        const stream = resp.#body;
        resp.#bodyUsed = true;
        return { status, statusText, headers, rawBytes: null, stream };
      };
    }

    constructor(body = null, init = undefined) {
      let status = 200;
      let statusText = "";
      let initHeaders = undefined;
      if (init !== undefined && init !== null) {
        if (typeof init !== "object") {
          throw new TypeError("Failed to construct 'Response': parameter 2 is not of type 'ResponseInit'.");
        }
        if (init.status !== undefined) {
          status = Number(init.status);
        }
        if (init.statusText !== undefined) {
          statusText = String(init.statusText);
        }
        if (init.headers !== undefined) {
          initHeaders = init.headers;
        }
      }
      if (!Number.isInteger(status) || status < 200 || status > 599) {
        throw new RangeError("Failed to construct 'Response': The status provided (" + status + ") is outside the range [200, 599].");
      }
      bridge.validateStatusText(statusText);
      if (body !== null && body !== undefined && bridge.isNullBodyStatus(status)) {
        throw new TypeError("Failed to construct 'Response': Response with null body status cannot have body");
      }
      this.#status = status;
      this.#statusText = statusText;
      this.#headers = new Headers(initHeaders);
      const extracted = extractBody(body);
      this.#body = extracted.stream;
      this.#rawBytes = extracted.bytes;
      this.#hadBody = extracted.stream !== null || extracted.bytes !== null;
      if (extracted.contentType !== null && !this.#headers.has("content-type")) {
        this.#headers.append("content-type", extracted.contentType);
      }
    }

    get type() { return this.#type; }
    get url() { return this.#url; }
    get redirected() { return this.#redirected; }
    get status() { return this.#status; }
    get ok() { return this.#status >= 200 && this.#status <= 299; }
    get statusText() { return this.#statusText; }
    get headers() { return this.#headers; }
    get body() {
      if (this.#body === null && this.#hadBody) {
        if (this.#rawBytes !== null) {
          this.#body = streamsInternal.createReadableStreamFromBytes(this.#rawBytes);
          this.#rawBytes = null;
        } else {
          this.#body = makeConsumedBodyStream();
        }
      }
      return this.#body;
    }
    get bodyUsed() {
      return this.#bodyUsed || (this.#body !== null && streamsInternal.isReadableStreamDisturbed(this.#body));
    }

    clone() {
      if (this.bodyUsed || (this.#body !== null && streamsInternal.isReadableStreamLocked(this.#body))) {
        throw new TypeError("Failed to execute 'clone' on 'Response': Response body is already used");
      }
      let bodyClone = null;
      let rawClone = null;
      if (this.#body !== null) {
        const branches = this.#body.tee();
        this.#body = branches[0];
        bodyClone = branches[1];
      } else if (this.#rawBytes !== null) {
        rawClone = this.#rawBytes.slice();
      }
      const cloned = new Response(null, {
        status: this.#status === 0 ? 200 : this.#status,
        statusText: this.#statusText,
      });
      cloned.#status = this.#status;
      cloned.#url = this.#url;
      cloned.#redirected = this.#redirected;
      cloned.#type = this.#type;
      cloned.#headers = dataInternal.headersIsImmutable(this.#headers)
        ? dataInternal.headersMakeImmutable(dataInternal.headersGetRawEntries(this.#headers))
        : new Headers(this.#headers);
      cloned.#body = bodyClone;
      cloned.#rawBytes = rawClone;
      cloned.#hadBody = this.#hadBody;
      return cloned;
    }

    async bytes() {
      if (this.#body === null && this.#rawBytes !== null) {
        if (this.bodyUsed) throw new TypeError("Body has already been consumed");
        this.#bodyUsed = true;
        const u8 = this.#rawBytes;
        this.#rawBytes = null;
        return u8;
      }
      return await consumeBodyBytes(this.#body, () => { this.#bodyUsed = true; }, () => this.bodyUsed);
    }

    async arrayBuffer() {
      const u8 = await this.bytes();
      return u8.byteOffset === 0 && u8.byteLength === u8.buffer.byteLength
        ? u8.buffer
        : u8.slice().buffer;
    }

    async text() {
      if (this.#body === null && this.#rawBytes !== null) {
        if (this.bodyUsed) throw new TypeError("Body has already been consumed");
        this.#bodyUsed = true;
        const u8 = this.#rawBytes;
        this.#rawBytes = null;
        return UTF8_DEC.decode(u8);
      }
      return await consumeBodyText(this.#body, () => { this.#bodyUsed = true; }, () => this.bodyUsed);
    }

    async json() {
      return JSON.parse(await this.text());
    }

    async blob() {
      const u8 = await this.bytes();
      const ct = this.#headers.get("content-type") ?? "";
      return new Blob([u8], { type: ct });
    }

    async formData() {
      const u8 = await this.bytes();
      return await parseFormDataBody(u8, this.#headers.get("content-type"));
    }

    static error() {
      return responseMakeInternal(0, "", "", false, [], null, "error");
    }

    static redirect(url, status = 302) {
      if (__ibex_argc() < 1) {
        throw new TypeError("Failed to execute 'redirect' on 'Response': 1 argument required.");
      }
      const parsed = new URL(String(url));
      const st = Number(status);
      if (st !== 301 && st !== 302 && st !== 303 && st !== 307 && st !== 308) {
        throw new RangeError("Failed to execute 'redirect' on 'Response': Invalid status code " + st);
      }
      return responseMakeInternal(st, "", "", false, [["location", parsed.href]], null, "default");
    }

    static json(data, init = undefined) {
      const encoded = JSON.stringify(data);
      if (encoded === undefined) {
        throw new TypeError("Failed to execute 'json' on 'Response': Value is not JSON serializable");
      }
      const r = new Response(UTF8_ENC.encode(encoded), init);
      if (!r.#headers.has("content-type")) {
        r.#headers.set("content-type", "application/json");
      }
      return r;
    }

    get [Symbol.toStringTag]() { return "Response"; }
  }

  let requestIsRequest;
  let requestExtractSync;
  let requestMakeServer;

  class Request {
    #method = "GET";
    #url = "";
    #headers;
    #signal;
    #redirect = "follow";
    #mode = "cors";
    #credentials = "same-origin";
    #cache = "default";
    #referrer = "about:client";
    #referrerPolicy = "";
    #integrity = "";
    #keepalive = false;
    #body = null;
    #bodyBytes = null;
    #bodySource = null;
    #hadBody = false;
    #bodyUsed = false;

    static {
      requestIsRequest = (v) => v !== null && v !== undefined && typeof v === "object" && (#method in v);
      requestExtractSync = (input, init, allowUpload) => {
        const req = (init === undefined && requestIsRequest(input)) ? input : new Request(input, init);
        if (req.bodyUsed) {
          throw new TypeError("Failed to execute 'fetch': Request body has already been used.");
        }
        let upload = null;
        let headers = req.#headers;
        if (req.#body !== null && streamsInternal.isReadableStreamLocked(req.#body)) {
          throw new TypeError("Request body is locked");
        }
        if (req.#body !== null && req.#bodyBytes === null) {
          if (!allowUpload || !takeUpload) {
            throw new TypeError("Failed to execute 'fetch': Streaming Request bodies are not yet supported on sync transport.");
          }
          if (req.#bodySource && !headers.has("content-length")) {
            headers = new Headers(headers);
            headers.append("content-length", String(req.#bodySource.byteLength));
          }
          if (!req.#url.startsWith("blob:")) upload = takeUpload(req.#body,headers,req.#signal,req.#bodySource);
        }
        const body = req.#bodyBytes;
        if (req.#body !== null || req.#bodyBytes !== null) {
          req.#bodyUsed = true;
          req.#bodyBytes = null;
        }
        // @ref LLP 0019.003#47-node-and-web-streams — release a claimed
        // upload before rejecting, without queuing a network event.
        if (allowUpload && coreInternal.signalIsAborted(req.#signal)) {
          if (upload) upload();
          throw coreInternal.signalReason(req.#signal);
        }
        return {
          method: req.#method,
          url: req.#url,
          headers: dataInternal.headersGetRawEntries(headers),
          body,
          upload,
          redirect: req.#redirect,
          signal: req.#signal,
        };
      };
      // @ref LLP 0019.002#2-pay-for-what-you-use-guarantees--upstream-change-ledger — zero-copy inbound server Request builder
      requestMakeServer = (method, url, headerPairs, ownedBodyOrNull, signal) => {
        const r = new Request(url);
        r.#method = String(method);
        r.#url = String(url);
        r.#headers = dataInternal.headersMakeImmutable(headerPairs ?? []);
        r.#signal = signal ?? coreInternal.createAbortSignal(false, undefined);
        if (ownedBodyOrNull !== null && ownedBodyOrNull !== undefined) {
          r.#bodyBytes = ownedBodyOrNull;
          r.#hadBody = true;
        } else {
          r.#bodyBytes = null;
          r.#hadBody = false;
        }
        return r;
      };
    }

    constructor(input, init = undefined) {
      if (__ibex_argc() < 1) {
        throw new TypeError("Failed to construct 'Request': 1 argument required.");
      }
      let method = "GET";
      let url = "";
      let headers = new Headers();
      let signal = null;
      let redirect = "follow";
      let mode = "cors";
      let credentials = "same-origin";
      let cache = "default";
      let referrer = "about:client";
      let referrerPolicy = "";
      let integrity = "";
      let keepalive = false;
      let bodyStream = null;
      let bodyBytes = null;

      const inputIsRequest = requestIsRequest(input);
      let inputHasBody = false;

      if (inputIsRequest) {
        method = input.#method;
        url = input.#url;
        headers = new Headers(input.#headers);
        signal = input.#signal;
        redirect = input.#redirect;
        mode = input.#mode;
        credentials = input.#credentials;
        cache = input.#cache;
        referrer = input.#referrer;
        referrerPolicy = input.#referrerPolicy;
        integrity = input.#integrity;
        keepalive = input.#keepalive;
        inputHasBody = input.#hadBody || input.#body !== null || input.#bodyBytes !== null;
      } else {
        const parsed = new URL(String(input));
        if (parsed.username !== "" || parsed.password !== "") {
          throw new TypeError("Failed to construct 'Request': Request cannot be constructed from a URL that includes credentials.");
        }
        url = parsed.href;
      }

      let initBody = null;
      let duplex;
      if (init !== undefined && init !== null) {
        if (typeof init !== "object") {
          throw new TypeError("Failed to construct 'Request': parameter 2 is not of type 'RequestInit'.");
        }
        if (init.method !== undefined) {
          method = bridge.parseHttpMethod(String(init.method));
        }
        if (init.headers !== undefined) {
          headers = new Headers(init.headers);
        }
        if (init.redirect !== undefined) {
          const r = String(init.redirect);
          if (r !== "follow" && r !== "error" && r !== "manual") {
            throw new TypeError("Failed to construct 'Request': invalid redirect mode '" + r + "'");
          }
          redirect = r;
        }
        if (init.mode !== undefined) mode = String(init.mode);
        if (init.credentials !== undefined) credentials = String(init.credentials);
        if (init.cache !== undefined) cache = String(init.cache);
        if (init.referrer !== undefined) referrer = String(init.referrer);
        if (init.referrerPolicy !== undefined) referrerPolicy = String(init.referrerPolicy);
        if (init.integrity !== undefined) integrity = String(init.integrity);
        if (init.keepalive !== undefined) keepalive = Boolean(init.keepalive);
        if (iterableBody) {
          duplex = init.duplex;
          if (duplex !== undefined && String(duplex) !== "half") {
            throw new TypeError("RequestInit: duplex must be half");
          }
        }
        if ("signal" in init) {
          if (init.signal === null || init.signal === undefined) {
            signal = null;
          } else {
            coreInternal.signalCheckBrand(init.signal);
            signal = init.signal;
          }
        }
        const rawBody = init.body;
        if (rawBody !== undefined && rawBody !== null) {
          initBody = rawBody;
        }
      }

      if ((method === "GET" || method === "HEAD") && (initBody !== null || inputHasBody)) {
        throw new TypeError("Failed to construct 'Request': Request with GET/HEAD method cannot have body.");
      }

      if (initBody !== null) {
        const extracted = extractBody(initBody);
        bodyStream = extracted.stream;
        if (Object.hasOwn(extracted, "source")) this.#bodySource = extracted.source;
        if (iterableBody && bodyStream !== null && !this.#bodySource) {
          if (keepalive) throw new TypeError("keepalive");
          if (duplex === undefined) throw new TypeError("RequestInit: duplex option is required when sending a body.");
          if (mode !== "cors" && mode !== "same-origin") throw new TypeError("Invalid mode for streaming request body");
          if (streamsInternal.isReadableStreamLocked(bodyStream) || streamsInternal.isReadableStreamDisturbed(bodyStream)) {
            throw new TypeError("Response body object should not be disturbed or locked");
          }
        }
        bodyBytes = extracted.bytes;
        if (extracted.contentType !== null && !headers.has("content-type")) {
          headers.append("content-type", extracted.contentType);
        }
      } else if (inputHasBody) {
        if (input.bodyUsed) {
          throw new TypeError("Failed to construct 'Request': Cannot construct a Request with a Request object that has already been used.");
        }
        if (input.#body !== null && streamsInternal.isReadableStreamLocked(input.#body)) {
          throw new TypeError("Failed to construct 'Request': Request body is locked.");
        }
        bodyStream = input.#body;
        bodyBytes = input.#bodyBytes;
        this.#bodySource = input.#bodySource;
        input.#body = null;
        input.#bodyBytes = null;
        input.#bodyUsed = true;
      }

      this.#method = method;
      this.#url = url;
      this.#headers = headers;
      this.#signal = signal !== null ? AbortSignal.any([signal]) : coreInternal.createAbortSignal(false, undefined);
      this.#redirect = redirect;
      this.#mode = mode;
      this.#credentials = credentials;
      this.#cache = cache;
      this.#referrer = referrer;
      this.#referrerPolicy = referrerPolicy;
      this.#integrity = integrity;
      this.#keepalive = keepalive;
      this.#body = bodyStream;
      this.#bodyBytes = bodyBytes;
      this.#hadBody = bodyStream !== null || bodyBytes !== null;
    }

    get method() { return this.#method; }
    get url() { return this.#url; }
    get headers() { return this.#headers; }
    get signal() { return this.#signal; }
    get redirect() { return this.#redirect; }
    get mode() { return this.#mode; }
    get credentials() { return this.#credentials; }
    get cache() { return this.#cache; }
    get referrer() { return this.#referrer; }
    get referrerPolicy() { return this.#referrerPolicy; }
    get integrity() { return this.#integrity; }
    get keepalive() { return this.#keepalive; }
    get duplex() { return "half"; }
    get body() {
      if (this.#body === null && this.#hadBody) {
        if (this.#bodyBytes !== null) {
          this.#body = streamsInternal.createReadableStreamFromBytes(this.#bodyBytes);
        } else {
          this.#body = makeConsumedBodyStream();
        }
      }
      return this.#body;
    }
    get bodyUsed() {
      return this.#bodyUsed || (this.#body !== null && streamsInternal.isReadableStreamDisturbed(this.#body));
    }

    clone() {
      if (this.bodyUsed || (this.#body !== null && streamsInternal.isReadableStreamLocked(this.#body))) {
        throw new TypeError("Failed to execute 'clone' on 'Request': Request body is already used");
      }
      let bodyClone = null;
      if (this.#body !== null) {
        const branches = this.#body.tee();
        this.#body = branches[0];
        bodyClone = branches[1];
      }
      const cloned = new Request(this.#url, {
        method: this.#method,
        headers: this.#headers,
        redirect: this.#redirect,
        mode: this.#mode,
        credentials: this.#credentials,
        cache: this.#cache,
        referrer: this.#referrer,
        referrerPolicy: this.#referrerPolicy,
        integrity: this.#integrity,
        keepalive: this.#keepalive,
        signal: this.#signal,
      });
      cloned.#body = bodyClone;
      cloned.#bodyBytes = this.#bodyBytes ? this.#bodyBytes.slice() : null;
      cloned.#bodySource = this.#bodySource;
      cloned.#hadBody = this.#hadBody;
      return cloned;
    }

    async bytes() {
      if (this.#body === null && this.#bodyBytes !== null) {
        if (this.bodyUsed) throw new TypeError("Body has already been consumed");
        this.#bodyUsed = true;
        const u8 = this.#bodyBytes;
        this.#bodyBytes = null;
        return u8.slice();
      }
      return await consumeBodyBytes(this.#body, () => { this.#bodyUsed = true; }, () => this.bodyUsed);
    }

    async arrayBuffer() {
      const u8 = await this.bytes();
      return u8.byteOffset === 0 && u8.byteLength === u8.buffer.byteLength
        ? u8.buffer
        : u8.slice().buffer;
    }

    async text() {
      if (this.#body === null && this.#bodyBytes !== null) {
        if (this.bodyUsed) throw new TypeError("Body has already been consumed");
        this.#bodyUsed = true;
        const u8 = this.#bodyBytes;
        this.#bodyBytes = null;
        return UTF8_DEC.decode(u8);
      }
      return await consumeBodyText(this.#body, () => { this.#bodyUsed = true; }, () => this.bodyUsed);
    }

    async json() {
      return JSON.parse(await this.text());
    }

    async blob() {
      const u8 = await this.bytes();
      const ct = this.#headers.get("content-type") ?? "";
      return new Blob([u8], { type: ct });
    }

    async formData() {
      const u8 = await this.bytes();
      return await parseFormDataBody(u8, this.#headers.get("content-type"));
    }

    get [Symbol.toStringTag]() { return "Request"; }
  }

  globalThis.Response = Response;
  globalThis.Request = Request;

  return {
    // @ref LLP 0019.003#45-worker-threads — keep the byte store private to
    // Web Core. The message encoder can only take a snapshot of a real Blob.
    streamAccess: {
      ...streamsInternal.streamAccess,
      installIterableBody(convert) { iterableBody = convert; },
      installFetchUpload(take) { takeUpload = take; },
      isBlob: dataInternal.blobIsBlob,
      isFile: dataInternal.fileIsFile,
      isUncloneable: x => requestIsRequest(x) || responseIsResponse(x) ||
        dataInternal.headersIsHeaders(x) || dataInternal.formDataIsFormData(x),
      createFileBlob: dataInternal.createFileBlob,
      copyBlob(value, local) {
        const store = dataInternal.blobGetBytes(value);
        if (!(store instanceof dataInternal.BlobRanges)) return store.slice().buffer;
        // A local slice or composite can share immutable parts. Never
        // serialize the host's reader into another worker.
        if (local && !store.direct) return value;
        throw Object.assign(new TypeError("Invalid state: File-backed Blobs are not cloneable"),
          { code: "ERR_INVALID_STATE" });
      },
      // @ref LLP 0019.003#31-paths — return an ordinary immutable fetch
      // response. The URL registry stays in the standalone host.
      blobResponse(blob,start,end,url,partial) {
        const bytes = dataInternal.blobGetBytes(blob);
        const headers = [["content-length",String(end-start)],["content-type",blob.type]];
        if (partial) headers.push(["content-range","bytes " + start + "-" + (end-1) + "/" + bytes.byteLength]);
        const body = bytes instanceof dataInternal.BlobRanges
          ? (partial ? bytes.slice(start,end) : bytes).stream() : bytes.subarray(start,end);
        return responseMakeInternal(partial ? 206 : 200,partial ? "Partial Content" : "OK",
          url,false,headers,body,"basic");
      },
    },
    responseMakeInternal,
    responseMakeStreaming,
    responseTakeForServer,
    streamDeliverChunk,
    streamDeliverClose,
    streamDeliverError,
    requestExtractSync,
    requestMakeServer,
    headersMakeImmutable: dataInternal.headersMakeImmutable,
    headersGetRawEntries: dataInternal.headersGetRawEntries,
    blobIsBlob: dataInternal.blobIsBlob,
    blobGetBytes: dataInternal.blobGetBytes,
  };
}
