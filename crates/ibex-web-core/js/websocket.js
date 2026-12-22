// WHATWG WebSockets Standard: `MessageEvent`, `CloseEvent`, and `WebSocket extends EventTarget`
// (`LLP 0010` Tier 3 `websocket`).
//
// URL normalization, close code/reason, and subprotocol validation are delegated to
// `ibex-web-data::ws` via `bridge`. Host transport callbacks (`open`, `send`, `close`) are
// optional host-mediated hooks; inbound events are delivered strictly on the session thread via
// the returned internal delivery methods stored in `web_slots[WEB_SLOT_WS]`.
//
// @ref LLP 0010#layer-2-spec-closed-modular-opt-in-web-core-cratesibex-web-core — Tier 3 WebSocket
// @ref LLP 0013#5-concrete-ibex3-gaps-closed-under-this-rfc — INTERNAL-guarded OCap WebSocket constructor & attributed bridge

export function init(bridge, coreInternal) {
  const INTERNAL = Symbol("WebSocket.internal");
  const BlobCtor = typeof globalThis.Blob === "function" ? globalThis.Blob : null;
  const URLCtor = globalThis.URL;
  const Uint8ArrayCtor = globalThis.Uint8Array;
  const ArrayBufferCtor = globalThis.ArrayBuffer;
  const arrayBufferIsView = ArrayBufferCtor.isView;
  const arrayFrom = Array.from;
  const DOMExceptionCtor = globalThis.DOMException;
  const TypeErrorCtor = globalThis.TypeError;
  const client = bridge.clientOptions;
  const HeadersCtor = client && globalThis.Headers;
  const encoder = client ? new TextEncoder() : null;
  const blobBytes = client && BlobCtor?.prototype.bytes;
  const blobSize = client && BlobCtor && Object.getOwnPropertyDescriptor(BlobCtor.prototype,"size").get;
  let nextWsId = 1;
  const openSockets = new Map();

  const MessageEvent = coreInternal.listenerAccess.messageEventClass();

  class ErrorEvent extends Event {
    #details;
    constructor(type, init) {
      if (__ibex_argc() < 1) throw new TypeErrorCtor("ErrorEvent requires a type");
      super(type,init);
      this.#details = {
        message:String(init?.message ?? ""), filename:String(init?.filename ?? ""),
        lineno:init?.lineno >>> 0, colno:init?.colno >>> 0, error:init?.error ?? null
      };
    }
    get message() { return this.#details.message; }
    get filename() { return this.#details.filename; }
    get lineno() { return this.#details.lineno; }
    get colno() { return this.#details.colno; }
    get error() { return this.#details.error; }
    get [Symbol.toStringTag]() { return "ErrorEvent"; }
  }

  class CloseEvent extends Event {
    #wasClean;
    #code;
    #reason;

    constructor(type, eventInitDict = undefined) {
      if (__ibex_argc() < 1) {
        throw new TypeError("Failed to construct 'CloseEvent': 1 argument required.");
      }
      if (eventInitDict !== undefined && eventInitDict !== null && typeof eventInitDict !== "object") {
        throw new TypeError("Failed to construct 'CloseEvent': parameter 2 is not of type 'CloseEventInit'.");
      }
      super(type, eventInitDict);
      this.#wasClean = eventInitDict ? Boolean(eventInitDict.wasClean) : false;
      this.#code = (eventInitDict && eventInitDict.code !== undefined) ? (Number(eventInitDict.code) & 0xFFFF) : 0;
      this.#reason = (eventInitDict && eventInitDict.reason !== undefined) ? String(eventInitDict.reason) : "";
    }

    get wasClean() { return this.#wasClean; }
    get code() { return this.#code; }
    get reason() { return this.#reason; }
    get [Symbol.toStringTag]() { return "CloseEvent"; }
  }

  let wsDeliverOpen;
  let wsDeliverText;
  let wsDeliverBinary;
  let wsDeliverError;
  let wsDeliverClose;
  let wsDeliverWritten;

  class WebSocket extends EventTarget {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSING = 2;
    static CLOSED = 3;

    #id;
    #url;
    #readyState = 0;
    #bufferedAmount = 0;
    #pending;
    #extensions = "";
    #protocol = "";
    #binaryType = "blob";
    #handlers = { open: null, message: null, error: null, close: null };
    #wrappers = { open: null, message: null, error: null, close: null };

    static {
      wsDeliverOpen = (id, protocol, extensions) => {
        const ws = openSockets.get(id);
        if (ws === undefined || ws.#readyState !== 0) return;
        ws.#readyState = 1;
        ws.#protocol = protocol ?? "";
        ws.#extensions = extensions ?? "";
        const ev = coreInternal.eventMakeTrusted("open");
        coreInternal.targetDispatchTrusted(ws, ev);
      };
      wsDeliverText = (id, text) => {
        const ws = openSockets.get(id);
        if (ws === undefined || ws.#readyState !== 1) return;
        const origin = new URLCtor(ws.#url).origin;
        const ev = new MessageEvent("message", { data: String(text), origin });
        coreInternal.targetDispatchTrusted(ws, ev);
      };
      wsDeliverBinary = (id, u8) => {
        const ws = openSockets.get(id);
        if (ws === undefined || ws.#readyState !== 1) return;
        const origin = new URLCtor(ws.#url).origin;
        const payload = (ws.#binaryType === "blob" && BlobCtor !== null)
          ? new BlobCtor([u8])
          : u8.slice().buffer;
        const ev = new MessageEvent("message", { data: payload, origin });
        coreInternal.targetDispatchTrusted(ws, ev);
      };
      wsDeliverWritten = (id, bytes) => {
        const ws = openSockets.get(id);
        if (ws) ws.#bufferedAmount -= bytes;
      };
      wsDeliverError = (id, message) => {
        const ws = openSockets.get(id);
        if (ws === undefined || ws.#readyState === 3) return;
        if (client) ws.#readyState = 3;
        const ev = client ? new ErrorEvent("error",{error:new TypeErrorCtor(message)}) :
          coreInternal.eventMakeTrusted("error");
        coreInternal.targetDispatchTrusted(ws, ev);
      };
      wsDeliverClose = (id, code, reason, wasClean) => {
        const ws = openSockets.get(id);
        if (ws === undefined) return;
        ws.#readyState = 3;
        openSockets.delete(id);
        const ev = new CloseEvent("close", {
          code: code ?? 1005,
          reason: reason ?? "",
          wasClean: Boolean(wasClean),
        });
        coreInternal.targetDispatchTrusted(ws, ev);
      };
    }

    constructor(url, protocols = [], token = undefined) {
      if (bridge.exposeGlobal === false && token !== INTERNAL) {
        throw new TypeErrorCtor("Illegal constructor");
      }
      if (__ibex_argc() < 1) {
        throw new TypeErrorCtor("Failed to construct 'WebSocket': 1 argument required.");
      }
      const normalizedUrl = bridge.parseWsUrl(String(url));
      // @ref LLP 0019.003#52-http-client — options belong to the
      // standalone client. Other hosts take only the protocol sequence.
      let fields;
      if (client && protocols != null && typeof protocols === "object" &&
          protocols[Symbol.iterator] === undefined) {
        const options = protocols;
        protocols = options.protocols;
        const headers = options.headers;
        if (headers !== undefined) {
          fields = [];
          new HeadersCtor(headers).forEach((v,k) => fields.push(k,v));
        }
      }
      let protoList;
      if (typeof protocols === "string") {
        protoList = [protocols];
      } else if (protocols === undefined || protocols === null) {
        protoList = [];
      } else {
        protoList = arrayFrom(protocols, (p) => String(p));
      }
      bridge.validateWsProtocols(protoList);
      super();
      this.#id = nextWsId++;
      this.#url = normalizedUrl;
      // Default to "blob" per WHATWG WebSockets §9.3.1 when Blob is installed, else "arraybuffer".
      this.#binaryType = BlobCtor !== null ? "blob" : "arraybuffer";
      // Authorize/open at the host boundary BEFORE registering in openSockets so denied opens leak nothing.
      bridge.hostOpen(this.#id, normalizedUrl, protoList, fields);
      openSockets.set(this.#id, this);
    }

    get url() { return this.#url; }
    get readyState() { return this.#readyState; }
    get bufferedAmount() { return this.#bufferedAmount; }
    get extensions() { return this.#extensions; }
    get protocol() { return this.#protocol; }
    get binaryType() { return this.#binaryType; }
    set binaryType(v) {
      const s = String(v);
      if (s === "blob" || s === "arraybuffer") {
        this.#binaryType = s;
      }
    }

    #setHandler(kind, fn) {
      const next = typeof fn === "function" ? fn : null;
      if (this.#wrappers[kind] !== null && next === null) {
        this.removeEventListener(kind, this.#wrappers[kind]);
        this.#wrappers[kind] = null;
      } else if (this.#wrappers[kind] === null && next !== null) {
        const w = (ev) => {
          const cur = this.#handlers[kind];
          if (typeof cur === "function") cur.call(this, ev);
        };
        this.#wrappers[kind] = w;
        this.addEventListener(kind, w);
      }
      this.#handlers[kind] = next;
    }

    get onopen() { return this.#handlers.open; }
    set onopen(fn) { this.#setHandler("open", fn); }
    get onmessage() { return this.#handlers.message; }
    set onmessage(fn) { this.#setHandler("message", fn); }
    get onerror() { return this.#handlers.error; }
    set onerror(fn) { this.#setHandler("error", fn); }
    get onclose() { return this.#handlers.close; }
    set onclose(fn) { this.#setHandler("close", fn); }

    send(data) {
      if (__ibex_argc() < 1) {
        throw new TypeErrorCtor("Failed to execute 'send' on 'WebSocket': 1 argument required.");
      }
      if (this.#readyState === 0) {
        throw new DOMExceptionCtor("Failed to execute 'send' on 'WebSocket': Still in CONNECTING state.", "InvalidStateError");
      }
      if (this.#readyState !== 1) return;
      if (BlobCtor !== null && data instanceof BlobCtor) {
        if (client) {
          this.#bufferedAmount += blobSize.call(data);
          this.#enqueue(async () => {
            const bytes = await blobBytes.call(data);
            if (this.#readyState !== 3) bridge.hostSendBinary(this.#id, bytes);
          });
        } else {
          data.bytes().then((u8) => {
            if (this.#readyState === 1) bridge.hostSendBinary(this.#id, u8);
          });
        }
        return;
      }
      if (data instanceof ArrayBufferCtor) data = new Uint8ArrayCtor(data);
      else if (arrayBufferIsView(data)) data = new Uint8ArrayCtor(data.buffer, data.byteOffset, data.byteLength);
      else data = String(data);
      const text = typeof data === "string";
      const write = text ? bridge.hostSendText : bridge.hostSendBinary;
      if (!this.#pending) {
        const n = write(this.#id,data);
        if (client) this.#bufferedAmount += n;
        return;
      }
      // A Blob read may span multiple turns. Snapshot later views before
      // returning to the caller and serialize the close frame last.
      const copy = text ? data : data.slice();
      this.#bufferedAmount += text ? encoder.encode(copy).length : copy.byteLength;
      this.#enqueue(() => write(this.#id,copy));
    }

    #enqueue(fn) {
      const work = (this.#pending || Promise.resolve()).then(() => {
        if (this.#readyState !== 3) return fn();
      });
      this.#pending = work;
      work.then(() => {
        if (this.#pending === work) this.#pending = undefined;
      }, () => {
        if (this.#pending !== work) return;
        this.#pending = undefined;
        if (this.#readyState !== 3) {
          this.#readyState = 2;
          bridge.hostClose(this.#id,1005,"");
        }
      });
    }

    close(code = undefined, reason = undefined) {
      let c = 1005;
      let hasCode = false;
      if (code !== undefined) {
        c = Number(code) & 0xFFFF;
        bridge.validateWsCloseCode(c);
        hasCode = true;
      }
      let r = "";
      if (reason !== undefined) {
        r = String(reason);
        bridge.validateWsCloseReason(r);
      }
      if (this.#readyState === 2 || this.#readyState === 3) return;
      this.#readyState = 2;
      const finish = () => bridge.hostClose(this.#id, hasCode ? c : 1005, r);
      if (this.#pending) this.#enqueue(finish);
      else finish();
    }

    get [Symbol.toStringTag]() { return "WebSocket"; }
  }
  WebSocket.prototype.CONNECTING = 0;
  WebSocket.prototype.OPEN = 1;
  WebSocket.prototype.CLOSING = 2;
  WebSocket.prototype.CLOSED = 3;

  globalThis.MessageEvent = MessageEvent;
  globalThis.CloseEvent = CloseEvent;
  if (client) {
    Object.defineProperty(globalThis,"ErrorEvent",{value:ErrorEvent,writable:true,configurable:true});
    for (const prototype of [WebSocket.prototype, CloseEvent.prototype, ErrorEvent.prototype])
      for (const key of Object.getOwnPropertyNames(prototype))
        if (key !== "constructor") Object.defineProperty(prototype,key,{enumerable:true});
  }
  if (bridge.exposeGlobal !== false) {
    globalThis.WebSocket = WebSocket;
  }

  function wsCreate(url, protocols = undefined) {
    return new WebSocket(url, protocols, INTERNAL);
  }

  return {
    WebSocket,
    WebSocketProto: WebSocket.prototype,
    MessageEvent,
    CloseEvent,
    ErrorEvent:client ? ErrorEvent : undefined,
    wsCreate,
    wsDeliverOpen,
    wsDeliverText,
    wsDeliverBinary,
    wsDeliverError,
    wsDeliverWritten,
    wsDeliverClose,
  };
}
