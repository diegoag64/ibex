// @ref LLP 0019.003#3-built-in-identity-and-discovery — preserve the VM's inert object
// inspector, but keep regular standalone string output free of diagnostic truncation.
export function init() {
  // Set enumerability before lockdown makes global descriptors permanent.
  // Leave any globals supplied by the application alone.
  for (const key of [
    "console", "Intl", "DOMException", "TextEncoder", "TextDecoder", "URLSearchParams", "URL",
    "Event", "CustomEvent", "EventTarget", "AbortSignal", "AbortController", "Performance",
    "ByteLengthQueuingStrategy", "CountQueuingStrategy", "ReadableStream",
    "ReadableStreamDefaultReader", "ReadableStreamDefaultController", "ReadableStreamBYOBReader",
    "ReadableByteStreamController", "ReadableStreamBYOBRequest", "WritableStream",
    "WritableStreamDefaultWriter", "WritableStreamDefaultController", "TransformStream",
    "TransformStreamDefaultController", "TextDecoderStream", "TextEncoderStream", "Blob",
    "File", "FormData", "Headers", "Response", "Request", "MessageEvent", "CloseEvent",
    "WebSocket", "CryptoKey", "SubtleCrypto", "Crypto",
  ]) {
    if (Object.getOwnPropertyDescriptor(globalThis, key)?.configurable)
      Object.defineProperty(globalThis, key, {enumerable: false});
  }
  if (Object.isFrozen(console)) return;
  for (const method of ["log", "info", "debug", "warn", "error"]) {
    const original = console[method];
    const stream = method === "warn" || method === "error" ? "stderr" : "stdout";
    console[method] = function (...args) {
      const first = args[0];
      if (typeof first === "string") {
        if (args.length === 1) {
          process[stream].write(first + "\n");
          return;
        }
        if (first.includes("%")) {
          const line = globalThis.__ibex_node_modules["node:util"].format(...args);
          process[stream].write(line + "\n");
          return;
        }
      }
      original(...args);
    };
  }
}
