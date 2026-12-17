// @ref LLP 0019.003#3-built-in-identity-and-discovery — preserve the VM's inert object
// inspector, but keep regular standalone string output free of diagnostic truncation.
export function init(standalone, collectionKind) {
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
  if (standalone && Object.getOwnPropertyDescriptor(globalThis,"console")?.configurable) {
    installWebInspectors(collectionKind);
    installConsole(collectionKind);
    return;
  }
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

// @ref LLP 0019.003#3-built-in-identity-and-discovery — the standalone
// console follows process streams. Install before lockdown and resolve the
// streams lazily so a restored CLI snapshot uses its own descriptors.
function installConsole(collectionKind) {
  const state = Symbol("console state");
  const util = () => globalThis.__ibex_node_modules["node:util"];
  function invalid(code,message,C = TypeError) {
    throw Object.assign(new C(message),{code});
  }
  function streamOption(name,stream) {
    if (!stream || typeof stream.write !== "function")
      invalid("ERR_CONSOLE_WRITABLE_STREAM","Console expects a writable stream instance for " + name);
  }
  function Console(stdout,stderr,ignoreErrors) {
    if (!new.target) return new Console(stdout,stderr,ignoreErrors);
    let groupIndentation, colorMode, inspectOptions;
    if (!stdout?.write && stdout && typeof stdout === "object")
      ({stdout,stderr,ignoreErrors,colorMode,inspectOptions,groupIndentation} = stdout);
    if (stderr === undefined) stderr = stdout;
    streamOption("stdout",stdout);
    streamOption("stderr",stderr);
    if (colorMode !== undefined && colorMode !== "auto" && typeof colorMode !== "boolean")
      invalid("ERR_INVALID_ARG_VALUE","The argument 'colorMode' must be one of: 'auto', true, false. Received " + util().inspect(colorMode));
    if (inspectOptions !== undefined) {
      if (!inspectOptions || typeof inspectOptions !== "object" || Array.isArray(inspectOptions)) {
        const received = inspectOptions === null ? "null" : Array.isArray(inspectOptions) ? "an instance of Array"
          : "type " + typeof inspectOptions + " (" + util().inspect(inspectOptions) + ")";
        invalid("ERR_INVALID_ARG_TYPE",'The "options.inspectOptions" property must be of type object. Received ' + received);
      }
      if (inspectOptions.colors !== undefined && colorMode !== undefined)
        invalid("ERR_INCOMPATIBLE_OPTION_PAIR",'Option "options.inspectOptions.color" cannot be used in combination with option "colorMode"');
    }
    if (groupIndentation !== undefined) {
      if (typeof groupIndentation !== "number")
        invalid("ERR_INVALID_ARG_TYPE","groupIndentation must be a number");
      if (!Number.isInteger(groupIndentation))
        invalid("ERR_OUT_OF_RANGE","groupIndentation must be an integer",RangeError);
      if (groupIndentation < 0 || groupIndentation > 1000)
        invalid("ERR_OUT_OF_RANGE","groupIndentation must be >= 0 && <= 1000",RangeError);
    }
    setup(this,{stdout,stderr,colorMode,inspectOptions,ignoreErrors,groupIndentation});
  }
  function setup(instance,options) {
    const settings = {...options,counts:new Map(),indent:"",step:" ".repeat(options.groupIndentation ?? 2)};
    Object.defineProperties(instance,{
      [state]:{value:settings},
      _times:{value:new Map(),configurable:true,writable:true},
      _stdout:{configurable:true,get(){return settings.stdout ?? process.stdout},set(v){settings.stdout=v}},
      _stderr:{configurable:true,get(){return settings.stderr ?? process.stderr},set(v){settings.stderr=v}},
    });
    for (const name of Object.keys(Console.prototype)) {
      const bound = instance[name].bind(instance);
      Object.defineProperty(bound,"name",{value:name,configurable:true});
      instance[name] = bound;
    }
  }
  function inspectOptions(c,out) {
    const {colorMode,inspectOptions} = c[state];
    const opts = inspectOptions instanceof Map ? inspectOptions.get(out) : inspectOptions;
    if (opts?.colors !== undefined) return opts;
    const colors = typeof colorMode === "boolean" ? colorMode
      : !!out.isTTY && (!out.getColorDepth || out.getColorDepth() > 1);
    return {...opts,colors};
  }
  const ignore = () => {};
  const guards = new WeakMap();
  function write(c,out,text) {
    const {indent,ignoreErrors} = c[state];
    const line = (indent ? indent + text.replace(/\n/g,"\n" + indent) : text) + "\n";
    if (ignoreErrors === false) { out.write(line); return; }
    // Protect just this write. The callback runs before an asynchronous
    // error event, so add at most one temporary handler per failed stream.
    let guard = guards.get(out);
    if (!guard) {
      guard = err => {
        if (err && out.listenerCount?.("error") === 0) out.once("error",ignore);
      };
      guards.set(out,guard);
    }
    const listen = out.listenerCount?.("error") === 0;
    try {
      if (listen) out.once("error",ignore);
      out.write(line,guard);
    } catch (error) {
      if (error instanceof RangeError && /stack/i.test(error.message)) throw error;
    } finally {
      if (listen) out.removeListener("error",ignore);
    }
  }
  function log(c,method,args) {
    const dc = globalThis.__ibex_node_modules["node:diagnostics_channel"];
    const channel = "console." + method;
    if (dc?.hasSubscribers(channel)) dc.channel(channel).publish(args);
    const out = method === "warn" || method === "error" ? c._stderr : c._stdout;
    const text = args.length === 1 && typeof args[0] === "string"
      ? args[0] : util().formatWithOptions(inspectOptions(c,out),...args);
    write(c,out,text);
  }
  function duration(ms) {
    if (ms < 1000) return Number(ms.toFixed(3)) + "ms";
    if (ms < 60000) return Number((ms/1000).toFixed(3)) + "s";
    const minutes = Math.floor(ms/60000);
    const seconds = (ms%60000/1000).toFixed(3).padStart(6,"0");
    if (minutes < 60) return minutes + ":" + seconds + " (m:ss.mmm)";
    return Math.floor(minutes/60) + ":" + String(minutes%60).padStart(2,"0") + ":" + seconds + " (h:mm:ss.mmm)";
  }
  function reportTime(c,label,method,args) {
    const start = c._times.get(label);
    if (!start) return process.emitWarning("No such label '" + label + "' for console." + method + "()");
    const [s,ns] = process.hrtime(start);
    c.log(label + ": " + duration(s*1000+ns/1e6),...args);
  }
  Object.assign(Console.prototype,{
    log(...args) { log(this,"log",args); },
    info(...args) { log(this,"info",args); },
    debug(...args) { log(this,"debug",args); },
    warn(...args) { log(this,"warn",args); },
    error(...args) { log(this,"error",args); },
    dir(value,opts) {
      const out = this._stdout;
      write(this,out,util().inspect(value,{...inspectOptions(this,out),customInspect:false,...opts}));
    },
    dirxml(...args) { log(this,"log",args); },
    trace(...args) {
      const err = {name:"Trace",message:util().format(...args)};
      Error.captureStackTrace(err,Console.prototype.trace);
      this.error(err.stack);
    },
    assert(condition,...args) {
      if (condition) return;
      if (!args.length) args.push("Assertion failed");
      else if (typeof args[0] === "string") args[0] = "Assertion failed: " + args[0];
      else args.unshift("Assertion failed:");
      this.warn(...args);
    },
    clear() {
      if (this._stdout.isTTY && process.env.TERM !== "dumb") this._stdout.write("\x1b[1;1H\x1b[0J");
    },
    group(...args) {
      if (args.length) this.log(...args);
      this[state].indent += this[state].step;
    },
    groupCollapsed(...args) { this.group(...args); },
    groupEnd() { this[state].indent = this[state].indent.slice(this[state].step.length); },
    count(label = "default") {
      label = "" + label;
      const counts = this[state].counts;
      const n = (counts.get(label) || 0) + 1;
      counts.set(label,n);
      this.log(label + ": " + n);
    },
    countReset(label = "default") {
      label = "" + label;
      if (!this[state].counts.delete(label)) process.emitWarning("Count for '" + label + "' does not exist");
    },
    time(label = "default") {
      label = "" + label;
      if (this._times.has(label)) return process.emitWarning("Label '" + label + "' already exists for console.time()");
      this._times.set(label,process.hrtime());
    },
    timeLog(label = "default",...args) { reportTime(this,"" + label,"timeLog",args); },
    timeEnd(label = "default") {
      label = "" + label;
      reportTime(this,label,"timeEnd",[]);
      this._times.delete(label);
    },
    table(data,properties) {
      if (properties !== undefined && !Array.isArray(properties))
        invalid("ERR_INVALID_ARG_TYPE","The properties argument must be an Array");
      if (data === null || typeof data !== "object") return this.log(data);
      this.log(renderTable(data,properties,util(),inspectOptions(this,this._stdout),collectionKind));
    }
  });
  let current = Object.create(Console.prototype);
  setup(current,{});
  current.Console = Console;
  Object.defineProperty(globalThis,"console",{
    enumerable:false,configurable:true,get:()=>current,set:v=>{current=v}
  });
}

// Keep column names separate from row data. Reading own data descriptors
// avoids triggering getters just to display an object.
function renderTable(data,properties,util,options,collectionKind) {
  const cell = v => util.inspect(v,{...options,depth:
    v && typeof v === "object" && !Array.isArray(v) && Object.keys(v).length > 2 ? -1 : 0});
  const rows = [];
  let headers;
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — take a copy
  // of a live iterator instead of consuming the caller's next entry.
  const kind = collectionKind(data);
  if (kind >= 1 && kind <= 6) {
    const pairs = kind === 1 || kind === 3;
    headers = pairs ? ["(iteration index)","Key","Values"] : ["(iteration index)","Values"];
    const entries = kind === 1 ? Map.prototype.entries.call(data) : kind === 2 ?
      Set.prototype.values.call(data) : collectionKind(data,true) ?? [];
    for (const entry of entries) {
      if (pairs) rows.push([String(rows.length),cell(entry[0]),cell(entry[1])]);
      else if (kind === 5) for (const v of entry) rows.push([String(rows.length),cell(v)]);
      else rows.push([String(rows.length),cell(entry)]);
    }
  } else {
    let primitives = false;
    const cols = new Set(properties?.map(String));
    const items = Object.keys(data).map(key => {
      const val = Object.getOwnPropertyDescriptor(data,key)?.value;
      const record = val !== null && typeof val === "object";
      if (!properties) {
        if (record) for (const k of Object.keys(val)) cols.add(k);
        else primitives = true;
      }
      return {key,val,record};
    });
    headers = ["(index)",...cols];
    if (primitives) headers.push("Values");
    for (const {key,val,record} of items) {
      const row = [key];
      for (const k of cols) {
        const d = record && Object.getOwnPropertyDescriptor(val,k);
        row.push(!d ? "" : "value" in d ? cell(d.value) : "[Getter]");
      }
      if (primitives) row.push(record ? "" : cell(val));
      rows.push(row);
    }
  }
  function width(text) {
    let n = 0;
    for (const ch of util.stripVTControlCharacters(text)) {
      const cp = ch.codePointAt(0);
      if (cp >= 0x300 && cp <= 0x36f) continue;
      const wide = cp >= 0x2e80 && cp <= 0xa4cf || cp >= 0xac00 && cp <= 0xd7a3 ||
        cp >= 0xff01 && cp <= 0xff60 || cp >= 0xffe0 && cp <= 0xffe6 || cp >= 0x1f300 && cp <= 0x1faff;
      n += wide ? 2 : 1;
    }
    return n;
  }
  const widths = headers.map(width);
  for (const row of rows) row.forEach((s,i)=>{widths[i]=Math.max(widths[i],width(s))});
  const rule = (a,b,c) => a + widths.map(w=>"─".repeat(w+2)).join(b) + c;
  const line = row => "│ " + row.map((s,i)=>s + " ".repeat(widths[i]-width(s))).join(" │ ") + " │";
  return [rule("┌","┬","┐"),line(headers),rule("├","┼","┤"),...rows.map(line),rule("└","┴","┘")].join("\n");
}

// @ref LLP 0019.003#31-paths — preview a separate cursor so logging a
// request does not advance its query iterator. Only read native URL fields.
function installWebInspectors(collectionKind) {
  const custom = Symbol.for("nodejs.util.inspect.custom");
  const entries = URLSearchParams.prototype.entries;
  const cursor = Object.getPrototypeOf(new URLSearchParams().entries());
  const next = cursor.next;
  function install(proto, fn) {
    Object.defineProperty(fn,"name",{value:"[nodejs.util.inspect.custom]"});
    Object.defineProperty(proto,custom,{value:fn,configurable:true,writable:true});
  }
  const readSignal = Object.getOwnPropertyDescriptor(AbortController.prototype,"signal").get;
  const readAborted = Object.getOwnPropertyDescriptor(AbortSignal.prototype,"aborted").get;
  function signalText(signal, options) {
    const value = readAborted.call(signal);
    return "AbortSignal { aborted: "+options.stylize(String(value),"boolean")+" }";
  }
  install(AbortSignal.prototype, function(depth,options) {
    if (depth < 0) return "[AbortSignal]";
    return depth === 0 ? "AbortSignal [Object]" : signalText(this,options);
  });
  install(AbortController.prototype, function(depth,options) {
    if (depth < 0) return "AbortController {}";
    if (depth === 0) return "AbortController [Object]";
    const signal = depth === 1 ? "[AbortSignal]" : signalText(readSignal.call(this),options);
    return "AbortController { signal: "+signal+" }";
  });
  function preview(iterator, pairs, depth, options, inspect) {
    if (depth < 0) return "[Object]";
    const label = pairs ? "URLSearchParams" : "URLSearchParams Iterator";
    const opts = {...options,depth:depth == null ? depth : depth-1};
    const items = [];
    let length = label.length + 4;
    for (;;) {
      const {value,done} = next.call(iterator);
      if (done) break;
      if (length > 32768 || items.length === 2048) { items.push("..."); break; }
      const text = pairs ? inspect(value[0],opts)+" => "+inspect(value[1],opts) : inspect(value,opts);
      length += text.length + (items.length ? 2 : 0);
      items.push(text);
    }
    if (!items.length && pairs) return label+" {}";
    const space = length > (options?.breakLength ?? 80) ? "\n  " : " ";
    return label+" {"+space+items.join(","+space)+" }";
  }
  const names = ["href","origin","protocol","username","password","host","hostname",
                 "port","pathname","search","searchParams","hash"];
  const getters = names.map(name => Object.getOwnPropertyDescriptor(URL.prototype,name).get);
  const methods = {
    params(depth,options,inspect) {
      return preview(entries.call(this),true,depth,options,inspect);
    },
    iterator(depth,options,inspect) {
      const copy = collectionKind(this,true);
      if (!copy) throw Object.assign(new TypeError('Value of "this" must be of type URLSearchParamsIterator'),
        {code:"ERR_INVALID_THIS"});
      return preview(copy,false,depth,options,inspect);
    },
    url(depth,options,inspect) {
      if (depth < 0) return "URL {}";
      const opts = {...options,depth:depth == null ? depth : depth-1};
      const fields = names.map((name,i) => name+": "+inspect(getters[i].call(this),opts));
      return "URL {\n  "+fields.join(",\n  ")+"\n}";
    },
  };
  install(URLSearchParams.prototype,methods.params);
  install(cursor,methods.iterator);
  install(URL.prototype,methods.url);
}
